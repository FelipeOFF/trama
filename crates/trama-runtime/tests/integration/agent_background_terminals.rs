//! The agent's background terminals (#175, H12 revised): the `terminal` tool starts a command in
//! the background and returns its handle at once, the command outlives the turn, the agent reads
//! its status and output, stops it or lists the thread's, and a `<terminal-notification>` tells
//! it when the command ended: in the next round of the open turn or, with the thread idle, in a
//! turn the runtime opens by itself (L86).
//!
//! The requests of the turns the runtime opens go to the server's side queue, which answers them
//! as the scripted model ends a turn, so each test reads them apart from the scripted ones.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::sync::Arc;

use common::anthropic::{message_end, message_start, text_block};
use common::server::is_title_request;
use common::{Env, Piece, Recorded, Reply, TestServer, finish, tool_use_block, wait_until};
use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::{ContentBlock, Role, ThreadId, TurnState};
use trama_runtime::{AgentTerminalStatus, Options, Prompt, TerminalInfo, TurnEvent};

/// A thread whose scripted model calls one tool per turn, in a runtime with background terminals.
struct Session {
    server: TestServer,
    env: Env,
    thread: Option<ThreadId>,
}

impl Session {
    async fn new() -> Self {
        Self::with(true).await
    }

    async fn with(background: bool) -> Self {
        let server = TestServer::start().await;
        server.side(
            |request| is_title_request(request) || woken(request),
            ended(),
        );
        let env = Env::with(&server, move |options: Options| {
            options.with_background_terminals(background)
        })
        .await;
        Self {
            server,
            env,
            thread: None,
        }
    }

    const fn thread(&self) -> ThreadId {
        self.thread.unwrap()
    }

    /// Runs a turn whose model calls `terminal` with `input` and then ends; returns the result
    /// it got and the request that carried it.
    async fn terminal(&mut self, input: Value) -> (String, bool, Value) {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", "terminal", &input)
                + &message_end("tool_use", 5),
        ));
        self.end_reply();
        self.turn().await;
        let request = self.server.requests().last().unwrap().json();
        let (content, is_error) = result(&request, "toolu_1");
        (content, is_error, request)
    }

    fn end_reply(&self) {
        self.server.reply(ended());
    }

    /// The file a [`gated`] command waits for, out of the checkout so it is no external edit.
    fn gate(&self) -> std::path::PathBuf {
        self.env.home().join("gate")
    }

    /// The `<terminal-notification>`s the thread's transcript holds, in order.
    async fn notices(&self) -> Vec<String> {
        let transcript = self.env.runtime.transcript(self.thread()).await.unwrap();
        notices_in(&transcript)
    }

    /// Waits until the thread holds the notice of the command with the handle and has no open
    /// turn, so the next prompt opens a turn; returns the notice. Both come from one read of the
    /// transcript, or a turn opened between two reads would go unseen.
    async fn delivered(&self, handle: &str) -> String {
        wait_until("the notice reaching the agent", async || {
            let transcript = self.env.runtime.transcript(self.thread()).await.ok()?;
            if !transcript
                .turns
                .iter()
                .all(|record| record.turn.state.is_final())
            {
                return None;
            }
            notices_in(&transcript)
                .into_iter()
                .find(|notice| notice.contains(&format!("terminal_id=\"{handle}\"")))
        })
        .await
    }

    /// The requests of the turns the runtime opened by itself for the notices.
    fn woken_requests(&self) -> Vec<Value> {
        self.server
            .side_requests()
            .iter()
            .filter(|request| woken(request))
            .map(Recorded::json)
            .collect()
    }

    async fn turn(&mut self) {
        let handle = match self.thread {
            None => self.env.start("Rode um comando").await,
            Some(thread) => self
                .env
                .runtime
                .prompt_thread(thread, Prompt::text("Rode um comando"))
                .await
                .unwrap()
                .started()
                .unwrap(),
        };
        self.thread = Some(handle.thread());
        finish(handle).await;
    }

    /// The agent's terminal with the handle, as the registry has it now.
    fn agent_terminal(&self, handle: &str) -> Option<TerminalInfo> {
        self.env
            .runtime
            .terminals(self.thread())
            .into_iter()
            .find(|info| {
                info.agent
                    .as_ref()
                    .is_some_and(|agent| agent.handle == handle)
            })
    }

    /// Waits until the agent's terminal with the handle ended, and returns how.
    async fn ended(&self, handle: &str) -> AgentTerminalStatus {
        wait_until("the background terminal ending", async || {
            let status = self.agent_terminal(handle)?.agent?.status;
            (status != AgentTerminalStatus::Running).then_some(status)
        })
        .await
    }
}

/// The `<terminal-notification>`s the transcript holds, in order.
fn notices_in(transcript: &trama_db::Transcript) -> Vec<String> {
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .filter(|message| message.role == Role::User)
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } if text.starts_with("<terminal-notification") => {
                Some(text.clone())
            }
            _ => None,
        })
        .collect()
}

/// The scripted model's reply that ends a turn.
fn ended() -> Reply {
    Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// Whether the request is the first of a turn the runtime opened for notices: its last message is
/// the person's side with only notices, after an answer of the agent that called no tool or, when
/// another command ended before the turn's first round, after the notices the turn opened with.
fn woken(request: &Recorded) -> bool {
    let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
    let Some(messages) = body["messages"].as_array() else {
        return false;
    };
    let [.., before, last] = messages.as_slice() else {
        return false;
    };
    let blocks = |message: &Value| message["content"].as_array().cloned().unwrap_or_default();
    let notice = |block: &Value| {
        block["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("<terminal-notification"))
    };
    let only_notices =
        |message: &Value| !blocks(message).is_empty() && blocks(message).iter().all(notice);
    last["role"] == "user"
        && blocks(last).iter().any(notice)
        && !blocks(last)
            .iter()
            .any(|block| block["type"] == "tool_result")
        && ((before["role"] == "assistant"
            && !blocks(before)
                .iter()
                .any(|block| block["type"] == "tool_use"))
            || (before["role"] == "user" && only_notices(before)))
}

/// A command that waits for the file `gate`, out of the checkout, before it prints `done`.
fn gated(gate: &std::path::Path) -> String {
    format!(
        "while [ ! -e '{}' ]; do sleep 0.05; done; echo done",
        gate.display()
    )
}

/// The result of the request's last call with the id, and whether it failed.
fn result(request: &Value, id: &str) -> (String, bool) {
    let result = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .rfind(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
        .unwrap();
    (
        result["content"].as_str().unwrap().to_owned(),
        result["is_error"].as_bool().unwrap(),
    )
}

/// The handle a started background terminal gave back.
fn handle_of(started: &str) -> String {
    let start = started.find("term_").unwrap();
    started[start..start + 17].to_owned()
}

/// The texts of the request's messages from the person's side that are terminal notifications.
fn notifications(request: &Value) -> Vec<String> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| message["role"] == "user")
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .filter(|text| text.starts_with("<terminal-notification"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_background_command_returns_its_handle_at_once_and_outlives_the_turn() {
    let mut session = Session::new().await;

    let (started, failed, _) = session
        .terminal(json!({ "command": "echo começou; sleep 600", "background": true }))
        .await;

    let handle = handle_of(&started);
    assert!(!failed);
    assert_eq!(
        started,
        format!(
            "Started in the background as terminal `{handle}`. You'll receive a \
             <terminal-notification> when it exits.\nRead its status and output with \
             {{\"session_id\": \"{handle}\"}}, or stop it with {{\"session_id\": \"{handle}\", \
             \"stop\": true}}."
        )
    );
    assert!(trama_tools::terminal::valid_handle(&handle));
    let info = session.agent_terminal(&handle).unwrap();
    assert!(info.background && info.running);
    assert_eq!(
        session
            .env
            .runtime
            .background_terminal_counts()
            .get(&session.thread()),
        Some(&1)
    );
    // The status reads the output so far, so it waits for the command's first line.
    let runtime = session.env.runtime.clone();
    wait_until("the command's first line", async || {
        let written = runtime.terminal_output(info.id)?.written;
        String::from_utf8_lossy(&written)
            .contains("começou")
            .then_some(())
    })
    .await;

    let (status, failed, _) = session.terminal(json!({ "session_id": handle })).await;

    assert!(!failed);
    assert!(
        status.starts_with(&format!("Terminal `{handle}` has been running for ")),
        "{status}"
    );
    assert!(
        status.contains("Command: echo começou; sleep 600"),
        "{status}"
    );
    assert!(status.contains("Output so far:\ncomeçou"), "{status}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_stops_a_background_command_and_lists_the_threads() {
    let mut session = Session::new().await;
    let (none, _, _) = session.terminal(json!({ "list": true })).await;
    let (started, _, _) = session
        .terminal(json!({ "command": "sleep 600", "background": true }))
        .await;
    let handle = handle_of(&started);

    let (listed, _, _) = session.terminal(json!({ "list": true })).await;
    let (stopping, failed, _) = session
        .terminal(json!({ "session_id": handle, "stop": true }))
        .await;
    let status = session.ended(&handle).await;
    session.delivered(&handle).await;
    let (again, _, _) = session
        .terminal(json!({ "session_id": handle, "stop": true }))
        .await;
    let (unknown, unknown_failed, _) = session
        .terminal(json!({ "session_id": "term_000000000000" }))
        .await;
    let (listed_after, _, request) = session.terminal(json!({ "list": true })).await;
    let (status_after, _, _) = session.terminal(json!({ "session_id": handle })).await;

    assert_eq!(none, "This thread has no background terminals.");
    assert_eq!(
        listed_after,
        format!("- `{handle}` (was stopped): sleep 600")
    );
    assert!(
        status_after.starts_with(&format!(
            "Terminal `{handle}` was stopped. Command: sleep 600"
        )),
        "{status_after}"
    );
    let stopped = notifications(&request);
    assert_eq!(stopped.len(), 1);
    assert_eq!(
        trama_runtime::terminal_update(&stopped[0]),
        Some("Background terminal stopped: sleep 600".to_owned())
    );
    assert_eq!(
        trama_runtime::terminal_update("<machine-load>x</machine-load>"),
        None
    );
    assert_eq!(listed, format!("- `{handle}` (running): sleep 600"));
    assert!(!failed);
    assert_eq!(
        stopping,
        format!(
            "Asked terminal `{handle}` to stop. You'll receive a <terminal-notification> once it \
             has."
        )
    );
    assert_eq!(status, AgentTerminalStatus::Stopped);
    assert_eq!(
        again,
        format!("Terminal `{handle}` was not running; it was stopped.")
    );
    assert!(unknown_failed);
    assert_eq!(
        unknown,
        "no background terminal `term_000000000000` exists in this thread; list them with \
         {\"list\": true}"
    );
    assert_eq!(
        session
            .env
            .runtime
            .background_terminal_counts()
            .get(&session.thread()),
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_is_told_once_that_the_command_exited_with_its_last_output() {
    let mut session = Session::new().await;
    let (started, _, _) = session
        .terminal(json!({ "command": "printf 'linha um\\nlinha dois\\n'", "background": true }))
        .await;
    let handle = handle_of(&started);
    assert_eq!(session.ended(&handle).await, AgentTerminalStatus::Exited(0));

    let notice = session.delivered(&handle).await;

    assert_eq!(
        vec![notice.clone()],
        vec![format!(
            "<terminal-notification terminal_id=\"{handle}\" status=\"exited\" exit_code=\"0\">\n\
             Background terminal `{handle}` exited with code 0. Command: printf 'linha \
             um\\nlinha dois\\n'\nRead its full output with {{\"session_id\": \"{handle}\"}}.\n\n\
             Last output:\nlinha um\nlinha dois\n</terminal-notification>"
        )]
    );
    assert_eq!(
        trama_runtime::terminal_update(&notice),
        Some(
            "Background terminal exited with code 0: printf 'linha um\\nlinha dois\\n'".to_owned()
        )
    );

    // A notification goes once.
    session.end_reply();
    session.turn().await;
    let request = session.server.requests().last().unwrap().json();
    assert_eq!(notifications(&request).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_notices_bound_the_output_by_lines_and_utf8_bytes() {
    let mut session = Session::new().await;
    let (long_lines, _, _) = session.terminal(json!({
        "command": "printf 'oldest\\n'; i=0; while [ \"$i\" -lt 200 ]; do echo kept; i=$((i+1)); done",
        "background": true,
    })).await;
    assert_eq!(
        session.ended(&handle_of(&long_lines)).await,
        AgentTerminalStatus::Exited(0)
    );
    session.delivered(&handle_of(&long_lines)).await;

    let (long_line, _, _) = session.terminal(json!({
        "command": "i=0; while [ \"$i\" -lt 6000 ]; do printf '€'; i=$((i+1)); done; printf 'end'",
        "background": true,
    })).await;
    assert_eq!(
        session.ended(&handle_of(&long_line)).await,
        AgentTerminalStatus::Exited(0)
    );
    session.delivered(&handle_of(&long_line)).await;

    let notices = session.notices().await;
    let output = |index: usize| {
        notices[index]
            .split_once("Last output:\n")
            .unwrap()
            .1
            .strip_suffix("\n</terminal-notification>")
            .unwrap()
    };
    assert_eq!(output(0).lines().collect::<Vec<_>>(), vec!["kept"; 200]);
    assert_eq!(output(1), "€".repeat(5460) + "end");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_round_of_the_turn_tells_the_agent_that_the_command_ended() {
    let mut session = Session::new().await;
    let release = Arc::new(Notify::new());
    session.server.reply(
        Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(
                    0,
                    "toolu_1",
                    "terminal",
                    &json!({ "command": "exit 3", "background": true }),
                ),
        )
        .then(Piece::Wait(Arc::clone(&release)))
        .then(Piece::Bytes(message_end("tool_use", 5).into_bytes())),
    );
    session.end_reply();
    let handle = session.env.start("Rode um comando").await;
    session.thread = Some(handle.thread());
    let thread = session.thread();
    let runtime = session.env.runtime.clone();
    let ended = wait_until("the background terminal ending", async || {
        runtime.terminals(thread).into_iter().find_map(|info| {
            let agent = info.agent?;
            (agent.status != AgentTerminalStatus::Running).then_some(agent)
        })
    })
    .await;
    release.notify_one();
    finish(handle).await;

    assert_eq!(ended.status, AgentTerminalStatus::Exited(3));
    assert_eq!(
        session
            .env
            .runtime
            .transcript(thread)
            .await
            .unwrap()
            .turns
            .len(),
        1,
        "the open turn took the notice"
    );
    let request = session.server.requests().last().unwrap().json();
    let notices = notifications(&request);
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0].starts_with(&format!(
            "<terminal-notification terminal_id=\"{}\" status=\"exited\" exit_code=\"3\">",
            ended.handle
        )),
        "{}",
        notices[0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_calls_timeout_closes_a_background_command() {
    let mut session = Session::new().await;
    std::fs::write(
        session.env.runtime.instance().settings(),
        json!({ "terminal": { "max_timeout_ms": 50 } }).to_string(),
    )
    .unwrap();

    let (started, _, _) = session
        .terminal(json!({ "command": "sleep 1; echo depois", "background": true }))
        .await;
    let survivor = handle_of(&started);
    let (started, _, _) = session
        .terminal(json!({ "command": "sleep 600", "background": true, "timeout_ms": 300 }))
        .await;
    let closed = handle_of(&started);

    assert!(started.ends_with(" It is closed once it has run for 300 ms in total."));
    assert_eq!(
        session.ended(&survivor).await,
        AgentTerminalStatus::Exited(0)
    );
    assert_eq!(session.ended(&closed).await, AgentTerminalStatus::TimedOut);

    session.delivered(&survivor).await;
    let timed_out = session.delivered(&closed).await;
    assert!(
        timed_out.starts_with(&format!(
            "<terminal-notification terminal_id=\"{closed}\" status=\"timed_out\">\n\
             Background terminal `{closed}` timed out and was closed. Command: sleep 600"
        )),
        "{timed_out}"
    );
    assert_eq!(
        trama_runtime::terminal_update(&timed_out),
        Some("Background terminal timed out: sleep 600".to_owned())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_runs_at_most_ten_background_commands() {
    let mut session = Session::new().await;
    let mut handles = Vec::new();
    for _ in 0..9 {
        let (started, _, _) = session
            .terminal(json!({ "command": "sleep 600", "background": true }))
            .await;
        handles.push(handle_of(&started));
    }

    let input = json!({ "command": "sleep 600", "background": true });
    session.server.reply(Reply::sse(
        message_start("msg_parallel", 10)
            + &tool_use_block(0, "toolu_a", "terminal", &input)
            + &tool_use_block(1, "toolu_b", "terminal", &input)
            + &message_end("tool_use", 5),
    ));
    session.end_reply();
    session.turn().await;
    let request = session.server.requests().last().unwrap().json();
    let (a, a_failed) = result(&request, "toolu_a");
    let (b, b_failed) = result(&request, "toolu_b");
    assert_ne!(a_failed, b_failed);
    let (refused, started) = if a_failed { (a, b) } else { (b, a) };
    handles.push(handle_of(&started));
    assert_eq!(
        session.env.runtime.background_terminals(session.thread()),
        10
    );

    let running = handles.iter().fold(String::new(), |list, handle| {
        list + "\n- " + handle + ": sleep 600"
    });
    assert_eq!(
        refused,
        format!(
            "This thread already runs 10 background terminals. Stop one with {{\"session_id\": \
             \"<id>\", \"stop\": true}} before starting another. Running terminals:{running}"
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_all_and_shutting_down_wait_for_background_commands() {
    let mut session = Session::new().await;
    let (a, _, _) = session
        .terminal(json!({ "command": "sleep 600", "background": true }))
        .await;
    let (b, _, _) = session
        .terminal(json!({ "command": "sleep 601", "background": true }))
        .await;
    session.env.runtime.stop_terminals(session.thread());
    assert_eq!(
        session.ended(&handle_of(&a)).await,
        AgentTerminalStatus::Stopped
    );
    assert_eq!(
        session.ended(&handle_of(&b)).await,
        AgentTerminalStatus::Stopped
    );
    session.delivered(&handle_of(&a)).await;
    session.delivered(&handle_of(&b)).await;

    let (started, _, _) = session
        .terminal(json!({ "command": "sleep 602", "background": true }))
        .await;
    let id = handle_of(&started);
    session
        .env
        .runtime
        .stop_background_commands_on_shutdown()
        .await;
    assert_eq!(
        session.agent_terminal(&id).unwrap().agent.unwrap().status,
        AgentTerminalStatus::Stopped
    );
    let (refused, failed, _) = session
        .terminal(json!({ "command": "sleep 603", "background": true }))
        .await;
    assert!(failed);
    assert!(refused.contains("The app is closing"));
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_the_thread_stops_its_background_commands() {
    let mut session = Session::new().await;
    let (started, _, _) = session
        .terminal(json!({ "command": "sleep 600", "background": true }))
        .await;
    let handle = handle_of(&started);

    session
        .env
        .runtime
        .archive_thread(session.thread())
        .await
        .unwrap();

    wait_until("the archived thread's terminal leaving", async || {
        session.agent_terminal(&handle).is_none().then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_ends_with_the_thread_idle_opens_a_turn_with_its_notice() {
    let mut session = Session::new().await;
    let (started, _, _) = session
        .terminal(json!({ "command": gated(&session.gate()), "background": true }))
        .await;
    let handle = handle_of(&started);
    // The thread's title request takes a reply of the side queue too; it goes first.
    wait_until("the title request", async || {
        session
            .server
            .side_requests()
            .iter()
            .any(is_title_request)
            .then_some(())
    })
    .await;
    let release = Arc::new(Notify::new());
    session.server.side_reply(
        Reply::sse(message_start("msg_3", 10) + &text_block(0, &["Viu o fim."]))
            .then(Piece::Wait(Arc::clone(&release)))
            .then(Piece::Bytes(message_end("end_turn", 1).into_bytes())),
    );

    std::fs::write(session.gate(), "").unwrap();
    let thread = session.thread();
    let runtime = session.env.runtime.clone();
    let mut woken = wait_until("the turn the notice opened", async || {
        runtime.take_woken_turn(thread)
    })
    .await;
    release.notify_one();
    let mut said = String::new();
    while let Some(event) = woken.next_event().await {
        if let TurnEvent::Text { text, .. } = event {
            said.push_str(&text);
        }
    }
    let notice = session.delivered(&handle).await;

    assert_eq!(said, "Viu o fim.");
    let transcript = session.env.runtime.transcript(thread).await.unwrap();
    assert_eq!(transcript.turns.len(), 2);
    let opened = &transcript.turns[1];
    assert_eq!(
        opened.turn.state,
        TurnState::Completed {
            stop: trama_core::StopReason::EndTurn
        }
    );
    let first = opened
        .messages
        .iter()
        .find(|message| message.role == Role::User)
        .unwrap();
    assert_eq!(
        first.content,
        [ContentBlock::Text {
            text: notice.clone()
        }]
    );
    assert!(
        notice.contains("status=\"exited\" exit_code=\"0\""),
        "{notice}"
    );
    let requests = session.woken_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(notifications(&requests[0]), [notice]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_the_person_cancels_keeps_the_notice_for_the_next_prompt() {
    let mut session = Session::new().await;
    let release = Arc::new(Notify::new());
    session.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(
                0,
                "toolu_1",
                "terminal",
                &json!({ "command": gated(&session.gate()), "background": true }),
            )
            + &message_end("tool_use", 5),
    ));
    session.server.reply(
        Reply::sse(message_start("msg_2", 10) + &text_block(0, &["Esperando."]))
            .then(Piece::Wait(Arc::clone(&release))),
    );
    let mut handle = session.env.start("Rode um comando").await;
    session.thread = Some(handle.thread());
    let thread = session.thread();
    while let Some(event) = handle.next_event().await {
        if matches!(event, TurnEvent::Text { .. }) {
            break;
        }
    }
    std::fs::write(session.gate(), "").unwrap();
    let runtime = session.env.runtime.clone();
    let ended = wait_until("the background terminal ending", async || {
        runtime.terminals(thread).into_iter().find_map(|info| {
            let agent = info.agent?;
            (agent.status != AgentTerminalStatus::Running).then_some(agent)
        })
    })
    .await;

    handle.cancel();
    let (_, outcome) = finish(handle).await;
    release.notify_one();
    session.end_reply();
    session.turn().await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    let transcript = session.env.runtime.transcript(thread).await.unwrap();
    assert_eq!(transcript.turns.len(), 2, "no turn opened by itself");
    let request = session.server.requests().last().unwrap().json();
    let notices = notifications(&request);
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains(&ended.handle));
    assert!(session.woken_requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_runtime_without_background_terminals_refuses_them_with_the_references_message() {
    let mut session = Session::with(false).await;

    let (refused, failed, _) = session
        .terminal(json!({ "command": "sleep 600", "background": true }))
        .await;

    assert!(failed);
    assert_eq!(
        refused,
        "Background terminals are not available in this thread. Run the command without \
         `background`."
    );
}
