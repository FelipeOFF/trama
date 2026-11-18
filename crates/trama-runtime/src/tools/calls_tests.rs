// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::sync::Arc;

use serde_json::{Value, json};
use trama_core::{ContentBlock, ModelRef, SystemClock};
use trama_llm::{CancellationToken, ToolDefinition};

use super::Calls;
use crate::bridge::Bridge;
use crate::tools::{
    INTERRUPTED, NestedInstructions, Pages, Tool, ToolContext, ToolFuture, ToolOutput, ToolSet,
};

/// Uma tool que nunca termina sozinha: a que grava a própria saída de cancelamento termina com ela
/// quando o turno a cancela; a outra fica presa, como numa leitura do disco.
struct Endless {
    name: &'static str,
    /// Se a chamada grava a própria saída de cancelamento.
    own_output: bool,
}

impl Tool for Endless {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name.to_owned(),
            description: "Never ends on its own.".to_owned(),
            input_schema: json!({ "type": "object" }),
        }
    }

    fn summary(&self, _: &Value) -> String {
        String::new()
    }

    fn records_cancellation(&self) -> bool {
        self.own_output
    }

    fn run(&self, _: Value, context: ToolContext) -> ToolFuture {
        let own_output = self.own_output;
        Box::pin(async move {
            if !own_output {
                std::future::pending::<()>().await;
            }
            context.cancel.cancelled().await;
            ToolOutput::error("shown so far\nCommand was interrupted by the user")
        })
    }
}

async fn calls() -> (tempfile::TempDir, Calls) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let db = Bridge::open(root.join("trama.db"), Arc::new(SystemClock))
        .await
        .unwrap();
    let checkout = root.clone();
    let turn = db
        .run(move |db| {
            let opened = db.open_workspace(&checkout)?;
            let thread = db.create_thread(opened.checkout.id, None)?;
            Ok(db
                .submit_prompt(
                    thread.id,
                    Vec::new(),
                    ModelRef::new("test", "test"),
                    thread.mutation_version,
                )?
                .turn()
                .unwrap()
                .0)
        })
        .await
        .unwrap();
    let tools = ToolSet::new(vec![
        Arc::new(Endless {
            name: "terminal",
            own_output: true,
        }),
        Arc::new(Endless {
            name: "reader",
            own_output: false,
        }),
    ]);
    let context = ToolContext {
        root,
        pages: Pages::new(db, turn.thread_id, turn.id),
        instructions: NestedInstructions::default(),
        cancel: CancellationToken::new(),
    };
    (dir, Calls::new(Arc::new(tools), context))
}

fn result(id: &str, content: &str) -> ContentBlock {
    ContentBlock::ToolResult {
        tool_use_id: id.to_owned(),
        content: content.to_owned(),
        is_error: true,
    }
}

#[tokio::test]
async fn cancelling_waits_for_each_call_to_record_its_cancellation_output() {
    let (_dir, mut calls) = calls().await;
    calls.start(0, "toolu_1", "terminal", json!({}));
    calls.start(1, "toolu_2", "reader", json!({}));

    calls.cancel().await;

    assert!(!calls.is_running());
    assert_eq!(
        calls.results(),
        [
            result(
                "toolu_1",
                "shown so far\nCommand was interrupted by the user"
            ),
            result("toolu_2", INTERRUPTED),
        ]
    );
}

#[tokio::test]
async fn aborting_drops_the_running_calls_without_output() {
    let (_dir, mut calls) = calls().await;
    calls.start(0, "toolu_1", "terminal", json!({}));

    calls.abort();

    assert_eq!(calls.results(), []);
}
