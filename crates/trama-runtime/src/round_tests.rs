//! As rodadas do turno de provider pela API do runtime: o modelo pede tools, o runtime as executa
//! durante o stream e chama o modelo de novo com os resultados, até ele parar sem pedir tool.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::fs;
use std::sync::Arc;

use crate::TurnEvent;
use crate::tools::{Tool, ToolContext, ToolFuture, ToolOutput, ToolSet};
use common::anthropic::{
    block_start, block_stop, delta, message_end, message_start, text_block, usage,
};
use common::{
    Ending, Env, Piece, Reply, TestServer, eventually, finish, next, reply, tool_use_block,
};
use serde_json::{Value, json};
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role, StopReason, TurnState};
use trama_db::Transcript;

fn tool_started(id: &str, name: &str, summary: &str) -> TurnEvent {
    TurnEvent::ToolStarted {
        id: id.to_owned(),
        name: name.to_owned(),
        summary: summary.to_owned(),
    }
}

fn tool_use(id: &str, name: &str, input: Value) -> ContentBlock {
    ContentBlock::ToolUse {
        id: id.to_owned(),
        name: name.to_owned(),
        input,
    }
}

fn tool_result(id: &str, content: &str, is_error: bool) -> ContentBlock {
    ContentBlock::ToolResult {
        tool_use_id: id.to_owned(),
        content: content.to_owned(),
        is_error,
    }
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text {
        text: text.to_owned(),
    }
}

/// Um bloco de raciocínio da Messages API com a assinatura.
fn signed_thinking(index: usize, thinking: &str, signature: &str) -> String {
    block_start(
        index,
        json!({ "type": "thinking", "thinking": "", "signature": "" }),
    ) + &delta(
        index,
        json!({ "type": "thinking_delta", "thinking": thinking }),
    ) + &delta(
        index,
        json!({ "type": "signature_delta", "signature": signature }),
    ) + &block_stop(index)
}

/// A saída de uma tool que o cancelamento do turno interrompeu.
const INTERRUPTED: &str = "Tool call was interrupted by the user.";

/// Os nomes das tools que o request oferece ao modelo.
fn offered_tools(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .map(|tool| tool["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tool_call_runs_and_the_next_round_sends_the_result_until_the_model_stops() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 20)
            + &text_block(0, &["Vou ler."])
            + &tool_use_block(1, "toolu_1", "read_file", &json!({ "path": "notas.txt" }))
            + &message_end("tool_use", 9),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 40) + &text_block(0, &["Diz oi."]) + &message_end("end_turn", 3),
    ));
    let env = Env::new(&server).await;
    fs::write(env.project().join("notas.txt"), "oi\ntchau\n").unwrap();

    let handle = env.start("Leia notas.txt").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert!(
        events.contains(&tool_started("toolu_1", "read_file", "notas.txt")),
        "{events:?}"
    );
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(outcome.turn.usage, Some(usage(60, 12).resolved(None)));
    let numbered = "     1\toi\n     2\ttchau\n";
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        offered_tools(&requests[0].json()),
        [
            "read_file",
            "list_directory",
            "grep",
            "read_tool_output",
            "read_thread",
            "fetch",
            "edit_file",
            "terminal",
            "trama_settings",
            "skill",
            "merge_checkout",
            "send_agent_message",
            "spawn_subthread",
            "list_subagent_models",
            "stop_subthread"
        ]
    );
    assert_eq!(
        common::without_checkout_path(&requests[1].json())["messages"],
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "Leia notas.txt" }] },
            { "role": "assistant", "content": [
                { "type": "text", "text": "Vou ler." },
                { "type": "tool_use", "id": "toolu_1", "name": "read_file",
                  "input": { "path": "notas.txt" } },
            ] },
            { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "toolu_1", "content": numbered,
                  "is_error": false },
            ] },
        ])
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let messages: Vec<_> = common::conversation(&transcript.turns[0].messages)
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, vec![text("Leia notas.txt")]),
            (
                Role::Assistant,
                vec![
                    text("Vou ler."),
                    tool_use("toolu_1", "read_file", json!({ "path": "notas.txt" }))
                ]
            ),
            (Role::User, vec![tool_result("toolu_1", numbered, false)]),
            (Role::Assistant, vec![text("Diz oi.")]),
        ]
    );
}

/// Os resultados de tool gravados no último turno, se já há algum.
fn results(transcript: &Transcript) -> Option<&[ContentBlock]> {
    transcript
        .turns
        .last()?
        .messages
        .iter()
        .find_map(|message| {
            let answers = message.role == Role::User
                && matches!(
                    message.content.first(),
                    Some(ContentBlock::ToolResult { .. })
                );
            answers.then_some(message.content.as_slice())
        })
}

/// Uma leitura controlada pelo teste: mantém a chamada pendente sem prender uma thread de I/O.
struct SlowRead {
    release: Arc<tokio::sync::Notify>,
    native: Arc<dyn Tool>,
}

impl SlowRead {
    fn install(env: &mut Env) -> Arc<tokio::sync::Notify> {
        let release = Arc::new(tokio::sync::Notify::new());
        let tool = Self {
            release: Arc::clone(&release),
            native: Arc::clone(ToolSet::native().get("read_file").unwrap()),
        };
        Arc::get_mut(&mut env.runtime.inner).unwrap().tools =
            Arc::new(ToolSet::new(vec![Arc::new(tool)]));
        release
    }
}

impl Tool for SlowRead {
    fn definition(&self) -> trama_llm::ToolDefinition {
        self.native.definition()
    }

    fn summary(&self, input: &Value) -> String {
        self.native.summary(input)
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        if input["path"] != "fila" {
            return self.native.run(input, context);
        }
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            release.notified().await;
            ToolOutput::ok("     1\tda fila\n")
        })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tools_start_during_the_stream_in_parallel_and_answer_in_tool_use_order() {
    let server = TestServer::start().await;
    let rest = Arc::new(tokio::sync::Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 20)
                + &tool_use_block(0, "toolu_1", "read_file", &json!({ "path": "fila" }))
                + &tool_use_block(1, "toolu_2", "read_file", &json!({ "path": "a.txt" })),
        )
        .then(Piece::Wait(Arc::clone(&rest)))
        .then(Piece::Bytes(
            (text_block(2, &["pronto"]) + &message_end("tool_use", 9)).into_bytes(),
        )),
    );
    server.reply(Reply::sse(
        message_start("msg_2", 40) + &text_block(0, &["Li."]) + &message_end("end_turn", 2),
    ));
    let mut env = Env::new(&server).await;
    let queue = SlowRead::install(&mut env);
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    let other = env.other_connection();
    let from_queue = tool_result("toolu_1", "     1\tda fila\n", false);
    let from_file = tool_result("toolu_2", "     1\ta\n", false);
    let streaming = |transcript: &Transcript| {
        !reply(transcript).is_some_and(|reply| reply.contains(&text("pronto")))
    };

    let handle = env.start("Leia os dois").await;
    let thread = handle.thread();
    let first = eventually(&other, thread, |transcript| results(transcript).is_some());
    queue.notify_one();
    let both = eventually(&other, thread, |transcript| {
        results(transcript).is_some_and(|results| results.len() == 2)
    });
    rest.notify_one();
    let (_, outcome) = finish(handle).await;

    assert!(streaming(&first), "a tool só começou no fim do stream");
    assert_eq!(results(&first), Some([from_file.clone()].as_slice()));
    assert!(
        streaming(&both),
        "a tool controlada só terminou no fim do stream"
    );
    assert_eq!(
        results(&both),
        Some([from_queue.clone(), from_file.clone()].as_slice())
    );
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let requests = server.requests();
    assert_eq!(
        common::without_checkout_path(&requests[1].json())["messages"][2],
        json!({ "role": "user", "content": [
            { "type": "tool_result", "tool_use_id": "toolu_1", "content": "     1\tda fila\n",
              "is_error": false },
            { "type": "tool_result", "tool_use_id": "toolu_2", "content": "     1\ta\n",
              "is_error": false },
        ] })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_cancels_running_tools_keeps_finished_ones_and_restarts_from_the_transcript() {
    let server = TestServer::start().await;
    let cut = Arc::new(tokio::sync::Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 20)
                + &signed_thinking(0, "Preciso ler os dois.", "assinatura-1")
                + &text_block(1, &["Vou ler."])
                + &tool_use_block(2, "toolu_1", "read_file", &json!({ "path": "fila" }))
                + &tool_use_block(3, "toolu_2", "read_file", &json!({ "path": "a.txt" })),
        )
        .then(Piece::Wait(Arc::clone(&cut)))
        .ending(Ending::Cut),
    );
    server.reply(Reply::sse(
        message_start("msg_2", 40)
            + &text_block(0, &["Uma não terminou."])
            + &message_end("end_turn", 2),
    ));
    let mut env = Env::new(&server).await;
    let _queue = SlowRead::install(&mut env);
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    let kept = vec![
        ContentBlock::Thinking(Reasoning::Anthropic {
            thinking: "Preciso ler os dois.".to_owned(),
            signature: "assinatura-1".to_owned(),
        }),
        tool_use("toolu_1", "read_file", json!({ "path": "fila" })),
        tool_use("toolu_2", "read_file", json!({ "path": "a.txt" })),
    ];
    let from_file = tool_result("toolu_2", "     1\ta\n", false);
    let other = env.other_connection();

    let handle = env.start("Leia os dois").await;
    let thread = handle.thread();
    // O stream cai só depois de a tool rápida terminar; a da fila ainda roda.
    eventually(&other, thread, |transcript| {
        results(transcript) == Some([from_file.clone()].as_slice())
    });
    cut.notify_one();
    let (events, outcome) = finish(handle).await;

    assert!(
        events.iter().any(|event| matches!(
            event,
            TurnEvent::Retrying {
                attempt: 1,
                category: FailureCategory::Network,
                ..
            }
        )),
        "{events:?}"
    );
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(outcome.turn.usage, Some(usage(60, 3).resolved(None)));
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        common::without_checkout_path(&requests[1].json())["messages"],
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "Leia os dois" }] },
            { "role": "assistant", "content": [
                { "type": "thinking", "thinking": "Preciso ler os dois.",
                  "signature": "assinatura-1" },
                { "type": "tool_use", "id": "toolu_1", "name": "read_file",
                  "input": { "path": "fila" } },
                { "type": "tool_use", "id": "toolu_2", "name": "read_file",
                  "input": { "path": "a.txt" } },
            ] },
            { "role": "user", "content": [
                { "type": "tool_result", "tool_use_id": "toolu_1",
                  "content": "Tool call did not complete.", "is_error": true },
                { "type": "tool_result", "tool_use_id": "toolu_2", "content": "     1\ta\n",
                  "is_error": false },
            ] },
        ])
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let messages: Vec<_> = common::conversation(&transcript.turns[0].messages)
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, vec![text("Leia os dois")]),
            (Role::Assistant, kept),
            (Role::User, vec![from_file]),
            (Role::Assistant, vec![text("Uma não terminou.")]),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_while_a_tool_runs_records_the_interrupted_output_and_ends_cancelled() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 20)
            + &tool_use_block(0, "toolu_1", "read_file", &json!({ "path": "fila" }))
            + &message_end("tool_use", 9),
    ));
    let mut env = Env::new(&server).await;
    let _queue = SlowRead::install(&mut env);

    let mut handle = env.start("Leia a fila").await;
    let thread = handle.thread();
    assert_eq!(
        next(&mut handle).await,
        Some(tool_started("toolu_1", "read_file", "fila"))
    );
    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(outcome.turn.usage, Some(usage(20, 9).resolved(None)));
    assert_eq!(server.requests().len(), 1);
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let messages: Vec<_> = common::conversation(&transcript.turns[0].messages)
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, vec![text("Leia a fila")]),
            (
                Role::Assistant,
                vec![tool_use("toolu_1", "read_file", json!({ "path": "fila" }))]
            ),
            (Role::User, vec![tool_result("toolu_1", INTERRUPTED, true)]),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_stream_while_a_tool_runs_records_the_interrupted_output() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 20)
                + &tool_use_block(0, "toolu_1", "read_file", &json!({ "path": "fila" }))
                + &text_block(1, &["Lendo"]),
        )
        .ending(Ending::Hang),
    );
    let mut env = Env::new(&server).await;
    let _queue = SlowRead::install(&mut env);

    let mut handle = env.start("Leia a fila").await;
    let thread = handle.thread();
    assert_eq!(
        next(&mut handle).await,
        Some(tool_started("toolu_1", "read_file", "fila"))
    );
    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let messages = &common::conversation(&transcript.turns[0].messages);
    assert_eq!(messages.len(), 3, "{messages:?}");
    assert_eq!(
        messages[1].content[0],
        tool_use("toolu_1", "read_file", json!({ "path": "fila" }))
    );
    assert_eq!(
        messages[2].content,
        [tool_result("toolu_1", INTERRUPTED, true)]
    );
}

struct CancellationOutput(String);

impl Tool for CancellationOutput {
    fn definition(&self) -> trama_llm::ToolDefinition {
        trama_llm::ToolDefinition {
            name: "terminal".to_owned(),
            description: "Returns its output when cancelled.".to_owned(),
            input_schema: json!({ "type": "object" }),
        }
    }

    fn summary(&self, _: &Value) -> String {
        String::new()
    }

    fn records_cancellation(&self) -> bool {
        true
    }

    fn run(&self, _: Value, context: ToolContext) -> ToolFuture {
        let output = self.0.clone();
        Box::pin(async move {
            context.cancel.cancelled().await;
            ToolOutput::error(output)
        })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_cancellation_output_is_paged_and_remains_readable_after_the_turn_closes() {
    let first = "x".repeat(16 * 1024);
    let last = "shown so far\nCommand was interrupted by the user";
    let output = first.clone() + last;
    for during_stream in [false, true] {
        let server = TestServer::start().await;
        let response =
            message_start("msg_1", 20) + &tool_use_block(0, "toolu_1", "terminal", &json!({}));
        server.reply(if during_stream {
            Reply::sse(response).ending(Ending::Hang)
        } else {
            Reply::sse(response + &message_end("tool_use", 9))
        });
        let mut env = Env::new(&server).await;
        Arc::get_mut(&mut env.runtime.inner).unwrap().tools =
            Arc::new(ToolSet::new(vec![Arc::new(CancellationOutput(
                output.clone(),
            ))]));

        let mut handle = env.start("Execute o comando").await;
        let thread = handle.thread();
        assert_eq!(
            next(&mut handle).await,
            Some(tool_started("toolu_1", "terminal", ""))
        );
        handle.cancel();
        let (_, outcome) = finish(handle).await;

        assert_eq!(outcome.turn.state, TurnState::Cancelled);
        assert_eq!(server.requests().len(), 1);
        let db = env.other_connection();
        let transcript = db.load_transcript(thread).unwrap();
        let [
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            },
        ] = results(&transcript).unwrap()
        else {
            panic!("expected the cancellation result");
        };
        assert_eq!(tool_use_id, "toolu_1");
        assert!(is_error);
        let start = content.find("`out_").expect("expected a retained output") + 1;
        let retained = &content[start..start + 16];
        assert_eq!(
            content,
            &(first.clone()
                + &format!(
                    "\n\n[This output is too long for one result, so it was retained as \
                     `{retained}` in 2 pages; this is page 1. Read the others with read_tool_output.]"
                ))
        );
        assert_eq!(db.tool_output(thread, retained).unwrap().unwrap().pages, 2);
        let saved_first = db.tool_output_page(thread, retained, 1).unwrap().unwrap();
        let saved_last = db.tool_output_page(thread, retained, 2).unwrap().unwrap();
        assert_eq!(saved_last, last);
        assert_eq!(saved_first + &saved_last, output);
    }
}

struct SlowCancellation {
    stopping: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl Tool for SlowCancellation {
    fn definition(&self) -> trama_llm::ToolDefinition {
        trama_llm::ToolDefinition {
            name: "terminal".to_owned(),
            description: "Waits for the test to acknowledge cancellation.".to_owned(),
            input_schema: json!({ "type": "object" }),
        }
    }

    fn summary(&self, _: &Value) -> String {
        String::new()
    }
    fn records_cancellation(&self) -> bool {
        true
    }
    fn run(&self, _: Value, context: ToolContext) -> ToolFuture {
        let stopping = Arc::clone(&self.stopping);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            context.cancel.cancelled().await;
            stopping.notify_one();
            release.notified().await;
            ToolOutput::error("visible output\nCommand was interrupted by the user")
        })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_waits_for_running_tools_and_gives_the_next_turn_their_cancellation_output() {
    for during_stream in [false, true] {
        let server = TestServer::start().await;
        let response =
            message_start("msg_1", 20) + &tool_use_block(0, "toolu_1", "terminal", &json!({}));
        server.reply(if during_stream {
            Reply::sse(response).ending(Ending::Hang)
        } else {
            Reply::sse(response + &message_end("tool_use", 9))
        });
        server.reply(Reply::sse(
            message_start("msg_2", 20) + &text_block(0, &["Pronto"]) + &message_end("end_turn", 3),
        ));
        let mut env = Env::new(&server).await;
        let stopping = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        Arc::get_mut(&mut env.runtime.inner).unwrap().tools =
            Arc::new(ToolSet::new(vec![Arc::new(SlowCancellation {
                stopping: Arc::clone(&stopping),
                release: Arc::clone(&release),
            })]));
        let mut old = env.start("Execute").await;
        let (thread, old_id) = (old.thread(), old.turn());
        assert_eq!(
            next(&mut old).await,
            Some(tool_started("toolu_1", "terminal", ""))
        );
        let other = env.other_runtime(&server, |options| options).await;
        let sending =
            tokio::spawn(async move { other.send_now(thread, crate::Prompt::text("Agora")).await });
        tokio::time::timeout(common::PATIENCE, stopping.notified())
            .await
            .unwrap();
        let db = env.other_connection();
        assert_eq!(db.open_turn(thread).unwrap().unwrap().id, old_id);
        assert_eq!(db.turn(old_id).unwrap().state, TurnState::Streaming);
        assert_eq!(server.requests().len(), 1);
        release.notify_one();
        let now = tokio::time::timeout(common::PATIENCE, sending)
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .started()
            .unwrap();
        finish(now).await;
        let (_, cancelled) = finish(old).await;
        assert_eq!(cancelled.turn.state, TurnState::Cancelled);
        let expected = tool_result(
            "toolu_1",
            "visible output\nCommand was interrupted by the user",
            true,
        );
        let transcript = db.load_transcript(thread).unwrap();
        assert_eq!(
            common::conversation(&transcript.turns[0].messages)[2].content,
            [expected]
        );
        assert_eq!(server.requests().len(), 2);
        let body = common::without_checkout_path(&server.requests()[1].json());
        assert_eq!(
            body["messages"][2]["content"][0]["content"],
            "visible output\nCommand was interrupted by the user"
        );
        assert_eq!(body["messages"][2]["content"][0]["is_error"], true);
    }
}
