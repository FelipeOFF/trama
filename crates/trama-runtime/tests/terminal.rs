//! O `terminal` pela API do runtime (H12, H13, H22): cada chamada roda o comando com `/bin/sh -c`
//! num PTY novo, no checkout ou no home, e o modelo recebe a saída visível com o desfecho.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, PATIENCE, Reply, TestServer, finish, next, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, StopReason, ThreadId, TurnState};
use trama_runtime::{MAX_TERMINAL_TIMEOUT_SETTING, Options, Prompt, TurnEvent};

/// O resultado que o modelo recebe de uma chamada.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    content: String,
    is_error: bool,
}

/// Uma conversa numa thread só, com um modelo roteirizado que chama uma tool por turno.
struct Session {
    server: TestServer,
    env: Env,
    thread: Option<ThreadId>,
}

impl Session {
    async fn new() -> Self {
        Self::with(|options| options).await
    }

    async fn with(adjust: impl FnOnce(Options) -> Options) -> Self {
        let server = TestServer::start().await;
        let env = Env::with(&server, adjust).await;
        Self {
            server,
            env,
            thread: None,
        }
    }

    /// O checkout, com o caminho sem symlinks, como o `pwd -P` o mostra.
    fn checkout(&self) -> std::path::PathBuf {
        fs::canonicalize(self.env.project()).unwrap()
    }

    /// Roda um turno na thread da conversa em que o modelo chama `name` com `input`, e devolve o
    /// resultado que o request seguinte leva a ele.
    async fn call(&mut self, name: &str, input: Value) -> Answer {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", name, &input)
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let handle = match self.thread {
            None => self.env.start("Rode um comando").await,
            Some(thread) => self
                .env
                .runtime
                .prompt_thread(thread, Prompt::text("Rode um comando"))
                .await
                .unwrap(),
        };
        self.thread = Some(handle.thread());
        let (_, outcome) = finish(handle).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        let request = self.server.requests().last().unwrap().json();
        let result = &request["messages"].as_array().unwrap().last().unwrap()["content"][0];
        assert_eq!(result["tool_use_id"], "toolu_1");
        Answer {
            content: result["content"].as_str().unwrap().to_owned(),
            is_error: result["is_error"].as_bool().unwrap(),
        }
    }

    async fn terminal(&mut self, input: Value) -> Answer {
        self.call("terminal", input).await
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_runs_in_sh_on_a_new_pty_in_the_checkout() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({
            "command": "pwd -P; test -t 0 && test -t 1 && echo tty; echo $0",
        }))
        .await;

    assert_eq!(
        answer,
        Answer {
            content: format!(
                "{}\ntty\n/bin/sh\nProcess exited with code 0",
                shown(&session.checkout())
            ),
            is_error: false,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn home_runs_the_command_in_the_home_folder() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({ "command": "pwd -P", "home": true }))
        .await;

    assert_eq!(
        answer.content,
        format!(
            "{}\nProcess exited with code 0",
            shown(&fs::canonicalize(session.env.home()).unwrap())
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_fails_ends_in_error_with_its_exit_code() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({ "command": "echo quebrou >&2; exit 3" }))
        .await;

    assert_eq!(
        answer,
        Answer {
            content: "quebrou\nProcess exited with code 3".to_owned(),
            is_error: true,
        }
    );
}

/// O que o modelo recebe de um comando que passou do tempo.
fn timed_out(shown: &str, millis: u64) -> Answer {
    Answer {
        content: format!(
            "{shown}Command timed out after {millis} ms and was killed. Its cleanup may not have \
             run, so locks, temporary files or partial changes it left behind can break later \
             commands."
        ),
        is_error: true,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn timeout_ms_kills_the_command_and_keeps_what_it_showed() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({ "command": "echo antes; sleep 30; echo depois", "timeout_ms": 300 }))
        .await;

    assert_eq!(answer, timed_out("antes\n", 300));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_maximum_timeout_setting_caps_every_command() {
    let mut session = Session::new().await;
    assert_eq!(MAX_TERMINAL_TIMEOUT_SETTING, "terminal.max_timeout_ms");
    fs::write(
        session.env.runtime.instance().settings(),
        json!({ "terminal": { "max_timeout_ms": 300 } }).to_string(),
    )
    .unwrap();

    let longer = session
        .terminal(json!({ "command": "sleep 30", "timeout_ms": 60_000 }))
        .await;
    let omitted = session.terminal(json!({ "command": "sleep 30" })).await;
    let zero = session
        .terminal(json!({ "command": "sleep 30", "timeout_ms": 0 }))
        .await;
    let shorter = session
        .terminal(json!({ "command": "sleep 30", "timeout_ms": 200 }))
        .await;
    let quick = session.terminal(json!({ "command": "echo rápido" })).await;

    assert_eq!(longer, timed_out("", 300));
    assert_eq!(omitted, timed_out("", 300));
    assert_eq!(zero, timed_out("", 300));
    assert_eq!(shorter, timed_out("", 200));
    assert_eq!(quick.content, "rápido\nProcess exited with code 0");
}

/// As linhas `first..=last` que o `seq` mostra.
fn numbers(first: u32, last: u32) -> String {
    (first..=last).fold(String::new(), |mut shown, number| {
        let _ = writeln!(shown, "{number}");
        shown
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_output_is_retained_in_pages_and_the_latest_comes_first() {
    let mut session = Session::new().await;

    let latest = session.terminal(json!({ "command": "seq 1 5000" })).await;
    let start = latest
        .content
        .find("`out_")
        .expect("o resultado não cita um handle")
        + 1;
    let handle = latest.content[start..start + 16].to_owned();
    let earlier = session
        .call("read_tool_output", json!({ "output": handle, "page": 1 }))
        .await;

    // A primeira página leva as linhas inteiras que cabem em 16 KiB: 3.888 bytes até o 999 e
    // 2.499 linhas de 5 bytes, do 1000 ao 3498.
    assert_eq!(
        latest,
        Answer {
            content: numbers(3499, 5000)
                + "Process exited with code 0\n\n"
                + &format!(
                    "[This output is too long for one result, so it was retained as `{handle}` \
                     in 2 pages; this is page 2, the latest. Read the earlier pages with \
                     read_tool_output.]"
                ),
            is_error: false,
        }
    );
    assert_eq!(
        earlier.content,
        numbers(1, 3498) + &format!("\n[Page 1 of 2 of `{handle}`.]")
    );
}

/// Espera `done` valer, ou desiste depois da paciência.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < PATIENCE, "{what} não aconteceu a tempo");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Se o processo com o pid gravado em `file` ainda existe.
fn alive(file: &Path) -> bool {
    let pid = fs::read_to_string(file).unwrap();
    std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_command_records_what_it_showed_and_its_session_is_killed() {
    let session = Session::new().await;
    let project = session.env.project();
    session.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(
                0,
                "toolu_1",
                "terminal",
                &json!({
                    "command": "sleep 30 & echo $! > fundo.pid; echo $$ > shell.pid; \
                                echo começou; touch pronto; wait",
                }),
            )
            + &message_end("tool_use", 5),
    ));
    let mut handle = session.env.start("Rode um comando").await;
    let thread = handle.thread();
    assert!(matches!(
        next(&mut handle).await,
        Some(TurnEvent::ToolStarted { name, .. }) if name == "terminal"
    ));
    eventually("o comando começar", || project.join("pronto").exists()).await;

    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    let transcript = session.env.runtime.transcript(thread).await.unwrap();
    let messages = &transcript.turns[0].messages;
    assert_eq!(
        messages.last().unwrap().content,
        [ContentBlock::ToolResult {
            tool_use_id: "toolu_1".to_owned(),
            content: "começou\nCommand was interrupted by the user".to_owned(),
            is_error: true,
        }]
    );
    eventually("o shell sair", || !alive(&project.join("shell.pid"))).await;
    eventually("o comando no fundo sair", || {
        !alive(&project.join("fundo.pid"))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_sees_the_visible_text_of_a_terminal_without_pagers() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({
            "command": "printf '\\033[1;31mvermelho\\033[0m\\n'; \
                        printf 'baixando 10%%\\rbaixando 100%%\\r\\n'; \
                        printf '\\033]0;título\\007fim\\n'; \
                        echo \"$TERM $PAGER $GIT_PAGER\"",
        }))
        .await;

    assert_eq!(
        answer.content,
        "vermelho\nbaixando 100%\nfim\ndumb cat cat\nProcess exited with code 0"
    );
}
