//! As saídas longas de tool pela API do runtime: uma saída acima de uma página fica guardada com a
//! thread em páginas, o modelo recebe a primeira com o handle `out_…` e lê as outras com
//! `read_tool_output`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fmt::Write;
use std::fs;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{StopReason, ThreadId, TurnState};
use trama_runtime::Prompt;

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
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self {
            server,
            env,
            thread: None,
        }
    }

    fn file(&self, relative: &str, content: &str) {
        fs::write(self.env.project().join(relative), content).unwrap();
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
            None => self.env.start("Use a tool").await,
            Some(thread) => self
                .env
                .runtime
                .prompt_thread(thread, Prompt::text("Use a tool"))
                .await
                .unwrap()
                .started()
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
}

/// Um texto de `lines` linhas que o `read_file` mostra com 64 bytes cada: 7 da numeração, 56 de
/// texto e a quebra. Uma página de 16 KiB leva 256 linhas inteiras.
fn long_text(lines: usize) -> String {
    (1..=lines).fold(String::new(), |mut text, line| {
        let _ = writeln!(text, "linha {line:>5} {}", "x".repeat(44));
        text
    })
}

/// As linhas `first..=last` de [`long_text`] como o `read_file` as numera.
fn numbered(first: usize, last: usize) -> String {
    (first..=last).fold(String::new(), |mut shown, line| {
        let _ = writeln!(shown, "{line:>6}\tlinha {line:>5} {}", "x".repeat(44));
        shown
    })
}

/// O handle `out_…` citado no resultado.
fn handle_in(answer: &Answer) -> String {
    let start = answer
        .content
        .find("`out_")
        .expect("o resultado não cita um handle")
        + 1;
    answer.content[start..start + 16].to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_output_is_retained_in_pages_and_the_model_reads_the_others_by_handle() {
    let mut session = Session::new().await;
    session.file("longo.txt", &long_text(1000));

    let first = session
        .call("read_file", json!({ "path": "longo.txt" }))
        .await;
    let handle = handle_in(&first);
    let second = session
        .call("read_tool_output", json!({ "output": handle, "page": 2 }))
        .await;
    let last = session
        .call("read_tool_output", json!({ "output": handle, "page": 4 }))
        .await;
    let again = session
        .call("read_tool_output", json!({ "output": handle }))
        .await;

    assert!(!first.is_error);
    assert_eq!(
        first.content,
        numbered(1, 256)
            + &format!(
                "\n[This output is too long for one result, so it was retained as `{handle}` in \
                 4 pages; this is page 1. Read the others with read_tool_output.]"
            )
    );
    assert_eq!(
        second,
        Answer {
            content: numbered(257, 512) + &format!("\n[Page 2 of 4 of `{handle}`.]"),
            is_error: false
        }
    );
    assert_eq!(
        last.content,
        numbered(769, 1000) + &format!("\n[Page 4 of 4 of `{handle}`.]")
    );
    assert_eq!(
        again.content,
        numbered(1, 256) + &format!("\n[Page 1 of 4 of `{handle}`.]")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_output_that_fits_one_page_comes_whole() {
    let mut session = Session::new().await;
    session.file("curto.txt", &long_text(256));

    let whole = session
        .call("read_file", json!({ "path": "curto.txt" }))
        .await;

    assert_eq!(
        whole,
        Answer {
            content: numbered(1, 256),
            is_error: false
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn read_tool_output_explains_a_handle_or_page_it_does_not_have() {
    let mut session = Session::new().await;
    session.file("longo.txt", &long_text(600));
    let first = session
        .call("read_file", json!({ "path": "longo.txt" }))
        .await;
    let handle = handle_in(&first);

    let past_the_end = session
        .call("read_tool_output", json!({ "output": handle, "page": 4 }))
        .await;
    let page_zero = session
        .call("read_tool_output", json!({ "output": handle, "page": 0 }))
        .await;
    let unknown = session
        .call("read_tool_output", json!({ "output": "out_000000000000" }))
        .await;
    let mut other_thread = Session {
        thread: None,
        ..session
    };
    let elsewhere = other_thread
        .call("read_tool_output", json!({ "output": handle }))
        .await;

    assert!(past_the_end.is_error, "{past_the_end:?}");
    assert_eq!(
        past_the_end.content,
        format!("`{handle}` has 3 pages; page 4 does not exist.")
    );
    assert!(page_zero.is_error, "{page_zero:?}");
    assert!(page_zero.content.contains("page 0"), "{page_zero:?}");
    assert!(unknown.is_error, "{unknown:?}");
    assert_eq!(
        unknown.content,
        "There is no retained output `out_000000000000` in this thread; use the `out_…` handle \
         shown in an earlier tool result."
    );
    assert!(elsewhere.is_error, "{elsewhere:?}");
    assert!(
        elsewhere.content.contains("in this thread"),
        "{elsewhere:?}"
    );
}
