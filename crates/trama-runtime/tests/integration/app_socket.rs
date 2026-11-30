//! The app's socket (L02, #139): a client runs its turns in the runtime that owns the socket and
//! follows them live, the owner's views follow them too, and a socket with no owner behind it
//! sends the client back to its own runtime.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::anthropic::{block_start, block_stop, delta, message_end, message_start, text_block};
use common::{Env, PATIENCE, Piece, Reply, TestServer, heard, next, tool_use_block, wait_until};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::sync::Notify;
use trama_core::{StopReason, TurnState};
use trama_runtime::ipc::{Client, ErrorKind, Server};
use trama_runtime::{
    Instance, InstanceEvent, ModelSpec, Prompt, RuntimeError, Sent, TurnEvent, TurnHandle,
};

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

/// The runtime that owns the socket, as the app opens it, and its server.
async fn owner(server: &TestServer) -> (Env, Server) {
    let env = Env::with(server, |options| options.with_open_requests(true)).await;
    let socket = Server::start(env.runtime.clone()).unwrap().unwrap();
    (env, socket)
}

async fn client(instance: &Instance) -> Client {
    tokio::time::timeout(PATIENCE, Client::connect(instance))
        .await
        .expect("the client did not connect in time")
        .expect("the app answers on its socket")
}

/// The text of the events, in order.
fn texts(events: &[TurnEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

async fn until_text(handle: &mut TurnHandle) -> String {
    tokio::time::timeout(PATIENCE, async {
        loop {
            let event = handle
                .next_event()
                .await
                .expect("the turn ended without text");
            if let TurnEvent::Text { text, .. } = event {
                return text;
            }
        }
    })
    .await
    .expect("the turn did not stream in time")
}

async fn finish(mut handle: TurnHandle) -> (Vec<TurnEvent>, trama_runtime::TurnOutcome) {
    tokio::time::timeout(PATIENCE, async move {
        let mut events = Vec::new();
        while let Some(event) = handle.next_event().await {
            events.push(event);
        }
        (events, handle.outcome().await.unwrap())
    })
    .await
    .expect("the turn did not end in time")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_runs_its_turn_in_the_owner_and_follows_it_live() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(held("Hello", &release, " there."));
    let (env, _socket) = owner(&server).await;
    let mut owners = env.runtime.subscribe();
    let client = client(env.runtime.instance()).await;

    let (mut handle, workspace) = client
        .start_thread(env.project(), false, Prompt::text("Say hello"))
        .await
        .unwrap();

    assert_eq!(
        workspace.created,
        Some(fs::canonicalize(env.project()).unwrap())
    );
    heard(&mut owners, |event| {
        *event
            == InstanceEvent::TurnStarted {
                thread: handle.thread(),
                turn: handle.turn(),
            }
    })
    .await;
    assert_eq!(until_text(&mut handle).await, "Hello");
    release.notify_one();
    let (events, outcome) = finish(handle).await;
    assert_eq!(texts(&events), " there.");
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owners_views_follow_the_clients_turn_from_its_first_event_and_can_cancel_it() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(held("Working", &release, " on it."));
    let (env, socket) = owner(&server).await;
    let client = client(env.runtime.instance()).await;
    let (mut handle, _) = client
        .start_thread(env.project(), false, Prompt::text("Work"))
        .await
        .unwrap();
    assert_eq!(until_text(&mut handle).await, "Working");

    let mut watch = socket
        .watch(handle.thread())
        .expect("the owner shares the client's turn");
    assert_eq!(watch.turn, handle.turn());
    let replayed = loop {
        match tokio::time::timeout(PATIENCE, watch.events.recv())
            .await
            .unwrap()
        {
            Some(TurnEvent::Text { text, .. }) => break text,
            Some(_) => {}
            None => panic!("the watch ended before the first text"),
        }
    };
    assert_eq!(replayed, "Working");
    watch.cancellation.cancel_turn(watch.turn);

    let (_, outcome) = finish(handle).await;
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    while tokio::time::timeout(PATIENCE, watch.events.recv())
        .await
        .unwrap()
        .is_some()
    {}
    assert!(socket.watch(outcome.turn.thread_id).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_client_cancels_the_turn_it_follows_through_the_owner() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(held("Long", &release, " answer."));
    let (env, _socket) = owner(&server).await;
    let client = client(env.runtime.instance()).await;
    let (mut handle, _) = client
        .start_thread(env.project(), false, Prompt::text("Go"))
        .await
        .unwrap();
    until_text(&mut handle).await;

    handle.cancel();

    let (_, outcome) = finish(handle).await;
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_to_a_running_thread_queues_and_the_handle_goes_on_with_the_next_turn() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(held("First", &release, " done."));
    server.reply(answer("Second done."));
    let (env, _socket) = owner(&server).await;
    let client = client(env.runtime.instance()).await;
    let (mut handle, _) = client
        .start_thread(env.project(), false, Prompt::text("One"))
        .await
        .unwrap();
    until_text(&mut handle).await;

    let queued = client
        .prompt_thread(handle.thread(), Prompt::text("Two"))
        .await
        .unwrap()
        .queued()
        .expect("the thread runs a turn, so the prompt waits in its queue");
    assert_eq!(queued.thread_id, handle.thread());
    release.notify_one();

    let first = handle.turn();
    let (events, outcome) = finish(handle).await;
    let next = events.iter().find_map(|event| match event {
        TurnEvent::NextTurn { ended, next } => Some((ended.id, next.turn.id)),
        _ => None,
    });
    let (ended, opened) = next.expect("the queue opened the next turn");
    assert_eq!(ended, first);
    assert_eq!(outcome.turn.id, opened);
    assert!(texts(&events).ends_with("Second done."));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_client_continues_the_last_thread_and_sends_now_through_the_owner() {
    let server = TestServer::start().await;
    server.reply(answer("First."));
    server.reply(answer("Again."));
    server.reply(answer("Now."));
    let (env, _socket) = owner(&server).await;
    let client = client(env.runtime.instance()).await;
    assert_eq!(
        client.last_thread(env.project(), false).await.unwrap(),
        None
    );
    let (handle, _) = client
        .start_thread(env.project(), false, Prompt::text("Start"))
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    let last = client.last_thread(env.project(), true).await.unwrap();
    assert_eq!(last, Some(thread));
    let Sent::Started(again) = client
        .prompt_thread(thread, Prompt::text("Again"))
        .await
        .unwrap()
    else {
        panic!("an idle thread opens a turn");
    };
    let (events, _) = finish(again).await;
    assert_eq!(texts(&events), "Again.");
    let now = client
        .send_now(thread, Prompt::text("Now"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (events, outcome) = finish(now).await;
    assert_eq!(texts(&events), "Now.");
    assert_eq!(outcome.turn.thread_id, thread);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owners_refusal_comes_to_the_client_with_its_kind() {
    let server = TestServer::start().await;
    let (env, _socket) = owner(&server).await;
    let client = client(env.runtime.instance()).await;

    let refused = client
        .start_thread(
            env.project(),
            false,
            Prompt::text("Hi").with_model(ModelSpec::new("nowhere", "model")),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(
            refused,
            RuntimeError::App {
                kind: ErrorKind::Usage,
                ..
            }
        ),
        "{refused:?}"
    );
    assert!(refused.is_usage());
    assert!(refused.to_string().contains("nowhere"), "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merge_confirmation_comes_to_the_client_and_its_answer_goes_back_to_the_owner() {
    merge_confirmation(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_confirmation_answered_in_the_app_stops_waiting_in_the_client() {
    merge_confirmation(true).await;
}

async fn merge_confirmation(in_app: bool) {
    let server = TestServer::start().await;
    let (env, _socket) = owner(&server).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({ "workspace": { "new_thread_checkout": "isolated" } }).to_string(),
    )
    .unwrap();
    let project = fs::canonicalize(env.project()).unwrap();
    fs::write(project.join("a.txt"), "one\n").unwrap();
    server.reply(tool_round(
        "edit_file",
        &json!({ "path": "a.txt", "edits": [{ "old_string": "one\n", "new_string": "two\n" }] }),
    ));
    server.reply(tool_round("merge_checkout", &json!({})));
    let release = Arc::new(Notify::new());
    server.reply(held("Merged", &release, "."));
    let client = client(env.runtime.instance()).await;
    let (mut handle, _) = client
        .start_thread(project.clone(), false, Prompt::text("Change and merge"))
        .await
        .unwrap();

    let mut asked = None;
    while let Some(event) = next(&mut handle).await {
        if let TurnEvent::Confirmation(prompt) = event {
            assert!(prompt.is_pending());
            if in_app {
                let pending = env.runtime.open_requests(handle.thread());
                let [open] = pending.as_slice() else {
                    panic!("expected one confirmation")
                };
                let trama_runtime::PersonRequest::Confirmation(local) = &open.request else {
                    panic!("expected a confirmation");
                };
                assert!(local.answer(true));
                tokio::time::timeout(PATIENCE, async {
                    while prompt.is_pending() {
                        tokio::task::yield_now().await;
                    }
                })
                .await
                .expect("the client should stop asking while the turn is still open");
            } else {
                assert!(prompt.answer(true));
            }
            assert!(!prompt.is_pending());
            release.notify_one();
            asked = Some(prompt.tool().to_owned());
        }
    }
    handle.outcome().await.unwrap();

    assert_eq!(asked.as_deref(), Some("merge_checkout"));
    assert_eq!(fs::read_to_string(project.join("a.txt")).unwrap(), "two\n");
}

fn tool_round(name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn one_owner_at_a_time_and_a_dead_owners_socket_is_no_owner() {
    let server = TestServer::start().await;
    let (env, socket) = owner(&server).await;
    let instance = env.runtime.instance().clone();
    assert!(
        Server::start(env.runtime.clone()).unwrap().is_none(),
        "the socket has an owner"
    );
    assert_eq!(socket.path(), instance.socket());

    drop(socket);
    assert!(!instance.socket().exists());
    // An owner that died leaves its socket behind, with nobody listening on it.
    drop(std::os::unix::net::UnixListener::bind(instance.socket()).unwrap());
    assert!(instance.socket().exists());
    assert!(Client::connect(&instance).await.is_none());

    let _socket = Server::start(env.runtime.clone()).unwrap().unwrap();
    client(&instance).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_that_does_not_answer_sends_the_client_away() {
    let dir = tempfile::tempdir().unwrap();
    let instance = Instance::at(dir.path());
    let listener = tokio::net::UnixListener::bind(instance.socket()).unwrap();
    let connecting = tokio::spawn(async move { Client::connect(&instance).await });
    let (mut stream, _) = tokio::time::timeout(PATIENCE, listener.accept())
        .await
        .unwrap()
        .unwrap();

    // Keep the unresponsive peer alive. Once the handshake times out, both halves must
    // close, even though the peer never sends EOF.
    assert!(connecting.await.unwrap().is_none());
    let mut request = Vec::new();
    tokio::time::timeout(PATIENCE, stream.read_to_end(&mut request))
        .await
        .unwrap()
        .unwrap();
    wait_until("the client stopped reading", async || {
        stream.write_all(b" ").await.err()
    })
    .await;
}

/// One line to the socket and the line that answers it.
async fn exchange(
    lines: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
    write: &mut tokio::net::unix::OwnedWriteHalf,
    line: &str,
) -> Value {
    write
        .write_all(format!("{line}\n").as_bytes())
        .await
        .unwrap();
    let mut answer = String::new();
    tokio::time::timeout(PATIENCE, lines.read_line(&mut answer))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&answer).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_socket_answers_what_is_not_a_request_of_a_session_with_its_error() {
    let server = TestServer::start().await;
    let (env, _socket) = owner(&server).await;
    let stream = UnixStream::connect(env.runtime.instance().socket())
        .await
        .unwrap();
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read);
    let mut ask = async |line: &str| exchange(&mut lines, &mut write, line).await;

    assert_eq!(ask("not json").await["error"]["code"], -32700);
    let wrong =
        ask(r#"{"jsonrpc":"1.0","id":0,"method":"initialize","params":{"version":1}}"#).await;
    assert_eq!(wrong["error"]["code"], -32600);
    assert_eq!(wrong["id"], 0);
    let early = ask(
        r#"{"jsonrpc":"2.0","id":1,"method":"thread/last","params":{"dir":"/","only_here":false}}"#,
    )
    .await;
    assert_eq!(early["error"]["code"], -32002);
    let mismatch =
        ask(r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"version":99}}"#).await;
    assert_eq!(mismatch["error"]["code"], -32001);
    let malformed =
        ask(r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{"version":"one"}}"#).await;
    assert_eq!(malformed["error"]["code"], -32602);
    let session =
        ask(r#"{"jsonrpc":"2.0","id":4,"method":"initialize","params":{"version":1}}"#).await;
    assert_eq!(session["result"]["version"], 1);
    let unknown = ask(r#"{"jsonrpc":"2.0","id":5,"method":"thread/fly"}"#).await;
    assert_eq!(unknown["error"]["code"], -32601);
}
