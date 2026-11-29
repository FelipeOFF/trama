//! The agent's background terminals (#175, H12 revised): the `terminal` tool starts a command in
//! the background and returns its handle at once, the command outlives the turn, the agent reads
//! its status and output, stops it or lists the thread's, and a `<terminal-notification>` tells
//! it, in the next round or the next turn, when the command ended.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::sync::Arc;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Piece, Reply, TestServer, finish, tool_use_block, wait_until};
use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::ThreadId;
use trama_runtime::{AgentTerminalStatus, Options, Prompt, TerminalInfo};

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
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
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
async fn the_next_turn_tells_the_agent_that_the_command_exited_with_its_last_output() {
    let mut session = Session::new().await;
    let (started, _, _) = session
        .terminal(json!({ "command": "printf 'linha um\\nlinha dois\\n'", "background": true }))
        .await;
    let handle = handle_of(&started);
    assert_eq!(session.ended(&handle).await, AgentTerminalStatus::Exited(0));

    session.end_reply();
    session.turn().await;

    let request = session.server.requests().last().unwrap().json();
    assert_eq!(
        notifications(&request),
        vec![format!(
            "<terminal-notification terminal_id=\"{handle}\" status=\"exited\" exit_code=\"0\">\n\
             Background terminal `{handle}` exited with code 0. Command: printf 'linha \
             um\\nlinha dois\\n'\nRead its full output with {{\"session_id\": \"{handle}\"}}.\n\n\
             Last output:\nlinha um\nlinha dois\n</terminal-notification>"
        )]
    );
    assert_eq!(
        trama_runtime::terminal_update(&notifications(&request)[0]),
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

    let (long_line, _, _) = session.terminal(json!({
        "command": "i=0; while [ \"$i\" -lt 6000 ]; do printf '€'; i=$((i+1)); done; printf 'end'",
        "background": true,
    })).await;
    assert_eq!(
        session.ended(&handle_of(&long_line)).await,
        AgentTerminalStatus::Exited(0)
    );
    session.end_reply();
    session.turn().await;

    let request = session.server.requests().last().unwrap().json();
    let notices = notifications(&request);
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

    session.end_reply();
    session.turn().await;
    let request = session.server.requests().last().unwrap().json();
    let timed_out = notifications(&request)
        .into_iter()
        .find(|text| text.contains(&closed))
        .unwrap();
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
