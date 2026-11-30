//! The `trama run` with the desktop app open (L02, #139): it goes through the app's socket, the
//! app runs the turn, and the CLI shows it live; with the app closed, or a socket the app left
//! when it died, the CLI runs alone, as before. A request of the CLI that runs alone shows in the
//! app that opens while it waits, and the app answers it (#138).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::anthropic::{block_start, block_stop, delta, message_end, message_start, text_block};
use common::app::{App, orphan_socket};
use common::pty::Pty;
use common::{
    Cli, PATIENCE, Piece, Reply, TestServer, interrupt, output, read_until, stderr, stdout,
    tool_use_block,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::{Notify, broadcast};
use trama_core::{ThreadId, TurnState};
use trama_runtime::{InstanceEvent, PersonRequest, Prompt};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A reply that sends `first`, waits for `release`, and then sends `rest` and ends.
fn held(first: &str, release: &Arc<Notify>, rest: &str) -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": first })),
    )
    .then(Piece::Wait(Arc::clone(release)))
    .then(Piece::Bytes(
        (delta(0, json!({ "type": "text_delta", "text": rest }))
            + &block_stop(0)
            + &message_end("end_turn", 3))
            .into_bytes(),
    ))
}

fn tool_round(name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    )
}

/// Waits until the app's runtime tells that a turn started, and returns its thread.
async fn started(events: &mut broadcast::Receiver<InstanceEvent>) -> ThreadId {
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let InstanceEvent::TurnStarted { thread, .. } = events.recv().await.unwrap() {
                return thread;
            }
        }
    })
    .await
    .expect("the app did not start a turn in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_app_open_trama_run_goes_through_its_socket_and_shows_the_turn_live() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(held("Hello", &release, " there."));
    let app = App::open(&cli, &server).await;
    let mut events = app.runtime.subscribe();

    let mut child = cli
        .trama(&server)
        .args(["run", "Say hello"])
        .spawn()
        .unwrap();
    let mut out = child.stdout.take().unwrap();

    let thread = started(&mut events).await;
    read_until(&mut out, "Hello").await;
    release.notify_one();
    let mut rest = String::new();
    tokio::time::timeout(PATIENCE, out.read_to_string(&mut rest))
        .await
        .unwrap()
        .unwrap();
    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();

    assert_eq!(rest, " there.\n");
    assert!(ran.status.success(), "{}", stderr(&ran));
    assert!(
        stderr(&ran).contains("virou um workspace novo do Trama"),
        "{}",
        stderr(&ran)
    );
    let transcript = app.runtime.transcript(thread).await.unwrap();
    assert_eq!(transcript.turns.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_app_closed_trama_run_runs_alone() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    server.reply(answer("Alone."));

    let ran = output(cli.trama(&server).args(["run", "Hi"])).await;

    assert!(ran.status.success(), "{}", stderr(&ran));
    assert_eq!(stdout(&ran), "Alone.\n");
    assert!(
        !trama_runtime::Instance::at(cli.instance())
            .socket()
            .exists()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_commands_use_the_app_and_show_the_fork_under_its_origin() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let app = App::open(&cli, &server).await;
    server.reply(answer("Done."));
    let mut events = app.runtime.subscribe();
    let ran = output(cli.trama(&server).args(["run", "Start"])).await;
    assert!(ran.status.success(), "{}", stderr(&ran));
    let origin = started(&mut events).await;
    let id = origin.to_string();
    let renamed = output(cli.trama(&server).args(["thread", "rename", &id, "Origin"])).await;
    assert!(renamed.status.success(), "{}", stderr(&renamed));
    let renamed_in_app = tokio::time::timeout(PATIENCE, async {
        loop {
            if matches!(events.recv().await.unwrap(), InstanceEvent::ThreadChanged { thread } if thread == origin) {
                break;
            }
        }
    }).await;
    assert!(renamed_in_app.is_ok());
    let tag = app
        .runtime
        .create_tag("Review", trama_core::TagColor::Gray)
        .await
        .unwrap();
    app.runtime
        .set_thread_tag(origin, tag.id, true)
        .await
        .unwrap();
    let tagged = output(cli.trama(&server).args(["thread", "tags", &id])).await;
    assert!(tagged.status.success(), "{}", stderr(&tagged));
    assert!(stdout(&tagged).contains("Review"));

    let made = output(cli.trama(&server).args(["thread", "fork", &id])).await;
    assert!(made.status.success(), "{}", stderr(&made));
    let forked = stdout(&made);
    let fork = forked.trim();
    for args in [vec!["thread", "list"], vec!["thread", "show", &id]] {
        let shown = output(cli.trama(&server).args(args)).await;
        assert!(shown.status.success(), "{}", stderr(&shown));
        assert!(
            stdout(&shown)
                .lines()
                .any(|line| line.starts_with(&format!("  {fork}")))
        );
    }

    for command in ["archive", "unarchive", "delete"] {
        let lifecycle = output(cli.trama(&server).args(["thread", command, fork])).await;
        assert!(lifecycle.status.success(), "{}", stderr(&lifecycle));
    }
    assert!(app.runtime.transcript(fork.parse().unwrap()).await.is_err());
    drop(app);
    // With the app closed, each command runs on the CLI's own runtime.
    let renamed = output(cli.trama(&server).args(["thread", "rename", &id, "Local"])).await;
    assert!(renamed.status.success(), "{}", stderr(&renamed));
    let tagged = output(cli.trama(&server).args(["thread", "tags", &id])).await;
    assert!(stdout(&tagged).contains("Review"), "{}", stderr(&tagged));
    let made = output(cli.trama(&server).args(["thread", "fork", &id])).await;
    assert!(made.status.success(), "{}", stderr(&made));
    let alone = stdout(&made).trim().to_owned();
    for command in ["archive", "unarchive", "delete"] {
        let lifecycle = output(cli.trama(&server).args(["thread", command, &alone])).await;
        assert!(lifecycle.status.success(), "{}", stderr(&lifecycle));
    }
    let shown = output(cli.trama(&server).args(["thread", "show", &id])).await;
    assert!(stdout(&shown).contains("Local"), "{}", stdout(&shown));
    assert!(!stdout(&shown).contains(&alone), "{}", stdout(&shown));
}

#[tokio::test(flavor = "multi_thread")]
async fn every_thread_command_sends_its_operation_to_the_socket() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let instance = trama_runtime::Instance::at(cli.instance());
    fs::create_dir_all(instance.dir()).unwrap();
    let listener = tokio::net::UnixListener::bind(instance.socket()).unwrap();
    let thread = ThreadId::new().to_string();
    let through = trama_core::MessageId::new().to_string();
    let commands = [
        vec!["archive", &thread],
        vec!["unarchive", &thread],
        vec!["delete", &thread],
        vec!["rename", &thread, "Renamed"],
        vec!["tags", &thread],
        vec!["fork", &thread, "--through", &through],
    ];
    for args in commands {
        let expected = args[0];
        let mut command = cli.trama(&server);
        command.arg("thread").args(args);
        let checking = tokio::time::timeout(PATIENCE, async {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut lines = BufReader::new(read).lines();
            let init: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(init["method"], "initialize");
            let accepted = json!({"jsonrpc": "2.0", "id": init["id"], "result": init["params"]});
            write
                .write_all(format!("{accepted}\n").as_bytes())
                .await
                .unwrap();
            let call: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(call["method"], "thread/operation");
            assert_eq!(call["params"]["operation"], expected);
            assert_eq!(call["params"]["thread"], thread);
            if expected == "fork" {
                assert_eq!(call["params"]["through"], through);
            }
            let reply = json!({
                "jsonrpc": "2.0", "id": call["id"],
                "error": {"code": -32010, "message": "rejected by the test socket"}
            });
            write
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        });
        let (ran, checked) = tokio::join!(output(&mut command), checking);
        checked.unwrap();
        assert!(!ran.status.success(), "{expected}");
        assert!(
            stderr(&ran).contains("rejected by the test socket"),
            "{expected}: {}",
            stderr(&ran)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_socket_left_by_a_dead_app_does_not_hold_the_cli() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    server.reply(answer("Still here."));
    orphan_socket(&cli.instance());

    let ran = output(cli.trama(&server).args(["run", "Hi"])).await;

    assert!(ran.status.success(), "{}", stderr(&ran));
    assert_eq!(stdout(&ran), "Still here.\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_does_not_answer_its_socket_does_not_hold_the_cli() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    server.reply(answer("Answered alone."));
    fs::create_dir_all(cli.instance()).unwrap();
    let listener =
        tokio::net::UnixListener::bind(trama_runtime::Instance::at(cli.instance()).socket())
            .unwrap();
    let hung = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        std::future::pending::<()>().await;
        drop(stream);
    });

    let ran = output(cli.trama(&server).args(["run", "Hi"])).await;

    assert!(ran.status.success(), "{}", stderr(&ran));
    assert_eq!(stdout(&ran), "Answered alone.\n");
    hung.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn through_the_app_a_prompt_to_a_running_thread_waits_in_its_queue() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(held("Busy", &release, " no more."));
    server.reply(answer("Read the queue."));
    let app = App::open(&cli, &server).await;
    let opened = app
        .runtime
        .open_workspace(cli.project())
        .await
        .unwrap()
        .opened
        .checkout
        .id;
    let mut running = app
        .runtime
        .start_thread(opened, Prompt::text("Work"))
        .await
        .unwrap();
    let thread = running.thread();
    tokio::time::timeout(PATIENCE, async {
        loop {
            let event = running
                .next_event()
                .await
                .expect("the turn ended without text");
            if matches!(event, trama_runtime::TurnEvent::Text { .. }) {
                break;
            }
        }
    })
    .await
    .expect("the turn did not stream in time");

    let ran = output(
        cli.trama(&server)
            .args(["run", "--thread", &thread.to_string(), "And this"]),
    )
    .await;

    assert!(ran.status.success(), "{}", stderr(&ran));
    assert!(
        stderr(&ran).contains("a mensagem ficou na fila"),
        "{}",
        stderr(&ran)
    );
    release.notify_one();
    while tokio::time::timeout(PATIENCE, running.next_event())
        .await
        .unwrap()
        .is_some()
    {}
    let outcome = running.outcome().await.unwrap();
    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn through_the_app_ctrl_c_cancels_the_turn_the_app_runs() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(held("Thinking", &release, " never."));
    let app = App::open(&cli, &server).await;
    let mut events = app.runtime.subscribe();
    let mut child = cli.trama(&server).args(["run", "Go"]).spawn().unwrap();
    let mut out = child.stdout.take().unwrap();
    let thread = started(&mut events).await;
    read_until(&mut out, "Thinking").await;

    interrupt(&child);

    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ran.status.code(), Some(130), "{}", stderr(&ran));
    let transcript = app.runtime.transcript(thread).await.unwrap();
    assert_eq!(transcript.turns[0].turn.state, TurnState::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn through_the_app_a_refused_model_is_a_usage_error() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let _app = App::open(&cli, &server).await;

    let ran = output(
        cli.trama(&server)
            .args(["run", "--model", "nowhere/model", "Hi"]),
    )
    .await;

    assert_eq!(ran.status.code(), Some(2), "{}", stderr(&ran));
    assert!(stderr(&ran).contains("nowhere"), "{}", stderr(&ran));
}

#[tokio::test(flavor = "multi_thread")]
async fn through_the_app_a_request_the_cli_cannot_ask_waits_for_its_answer_in_the_app() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let app = App::open(&cli, &server).await;
    fs::write(
        app.runtime.instance().settings(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    fs::write(cli.project().join("a.txt"), "one\n").unwrap();
    server.reply(tool_round(
        "edit_file",
        &json!({ "path": "a.txt", "edits": [{ "old_string": "one\n", "new_string": "two\n" }] }),
    ));
    server.reply(tool_round("merge_checkout", &json!({})));
    server.reply(answer("Merged."));
    let mut events = app.runtime.subscribe();
    let mut child = cli
        .trama(&server)
        .args(["run", "Change and merge"])
        .spawn()
        .unwrap();
    let mut err = child.stderr.take().unwrap();

    read_until(&mut err, "it waits for an answer in the Trama app").await;
    let thread = started(&mut events).await;
    let open = app.runtime.open_requests(thread);
    let [open] = open.as_slice() else {
        panic!("one request waits in the app: {open:?}");
    };
    let PersonRequest::Confirmation(prompt) = &open.request else {
        panic!("the merge asks for a confirmation: {open:?}");
    };
    assert!(prompt.answer(true));

    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(ran.status.success());
    assert_eq!(
        fs::read_to_string(cli.project().join("a.txt")).unwrap(),
        "two\n"
    );
}

/// Waits until the app's runtime has a request open, and returns it.
async fn open_in(
    app: &App,
    events: &mut tokio::sync::mpsc::UnboundedReceiver<InstanceEvent>,
) -> trama_runtime::OpenRequest {
    tokio::time::timeout(PATIENCE, async {
        while let Some(event) = events.recv().await {
            if let InstanceEvent::RequestOpened { thread, request } = event
                && let Some(open) = app
                    .runtime
                    .open_requests(thread)
                    .into_iter()
                    .find(|open| open.key == request)
            {
                return open;
            }
        }
        panic!("the app's event stream closed before the request opened");
    })
    .await
    .expect("the request of the CLI did not show in the app in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_of_the_cli_running_alone_shows_in_the_app_that_opens_and_takes_its_answer() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let instance = trama_runtime::Instance::at(cli.instance());
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        instance.settings(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    fs::write(cli.project().join("a.txt"), "one\n").unwrap();
    server.reply(tool_round(
        "edit_file",
        &json!({ "path": "a.txt", "edits": [{ "old_string": "one\n", "new_string": "two\n" }] }),
    ));
    server.reply(tool_round("merge_checkout", &json!({})));
    server.reply(answer("Merged."));
    let pty = Pty::open();
    let mut child = cli
        .trama(&server)
        .args(["run", "Change and merge"])
        .stdin(pty.stdin())
        .spawn()
        .unwrap();
    let mut err = child.stderr.take().unwrap();
    read_until(&mut err, "s confirma, Enter ou n recusa").await;

    let app = App::open(&cli, &server).await;
    let mut events = app.runtime.subscribe_inbox();
    let open = open_in(&app, &mut events).await;
    let PersonRequest::Confirmation(prompt) = &open.request else {
        panic!("the merge asks for a confirmation: {open:?}");
    };
    assert_eq!(prompt.tool(), "merge_checkout");
    assert!(prompt.answer(true));

    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let mut rest = String::new();
    tokio::time::timeout(PATIENCE, err.read_to_string(&mut rest))
        .await
        .unwrap()
        .unwrap();
    assert!(ran.status.success(), "{rest}");
    assert!(rest.contains("o pedido não está mais aberto"), "{rest}");
    assert_eq!(
        fs::read_to_string(cli.project().join("a.txt")).unwrap(),
        "two\n"
    );
    tokio::time::timeout(PATIENCE, async {
        while let Some(event) = events.recv().await {
            if matches!(event, InstanceEvent::RequestClosed { request, .. } if request == open.key)
            {
                return;
            }
        }
        panic!("the app's event stream closed before the request closed");
    })
    .await
    .expect("the app did not close the request in time");
    assert!(app.runtime.open_requests(open.thread).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn running_alone_with_json_a_request_waits_for_the_answer_of_the_open_app() {
    let cli = Cli::new();
    let server = TestServer::start().await;
    let app = App::open(&cli, &server).await;
    fs::write(
        app.runtime.instance().settings(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    fs::write(cli.project().join("a.txt"), "one\n").unwrap();
    server.reply(tool_round(
        "edit_file",
        &json!({ "path": "a.txt", "edits": [{ "old_string": "one\n", "new_string": "two\n" }] }),
    ));
    server.reply(tool_round("merge_checkout", &json!({})));
    server.reply(answer("Merged."));
    let mut events = app.runtime.subscribe_inbox();
    // `--sandbox` runs alone even with the app open (L44), and `--json` cannot ask (#180).
    let mut child = cli
        .trama(&server)
        .args(["run", "--json", "--sandbox", "Change and merge"])
        .spawn()
        .unwrap();
    let mut err = child.stderr.take().unwrap();

    read_until(
        &mut err,
        "com --json, it waits for an answer in the Trama app",
    )
    .await;
    let open = open_in(&app, &mut events).await;
    let PersonRequest::Confirmation(prompt) = &open.request else {
        panic!("the merge asks for a confirmation: {open:?}");
    };
    assert!(prompt.answer(true));

    let ran = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(ran.status.success());
    assert_eq!(
        fs::read_to_string(cli.project().join("a.txt")).unwrap(),
        "two\n"
    );
}
