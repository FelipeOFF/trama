// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use trama_core::ContentBlock;
use trama_llm::{CancellationToken, ToolDefinition};

use super::Calls;
use crate::tools::{
    INTERRUPTED, NestedInstructions, Tool, ToolContext, ToolFuture, ToolOutput, ToolSet,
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

fn calls() -> Calls {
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
        root: PathBuf::from("/"),
        instructions: NestedInstructions::default(),
        cancel: CancellationToken::new(),
    };
    Calls::new(Arc::new(tools), context)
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
    let mut calls = calls();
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
    let mut calls = calls();
    calls.start(0, "toolu_1", "terminal", json!({}));

    calls.abort();

    assert_eq!(calls.results(), []);
}
