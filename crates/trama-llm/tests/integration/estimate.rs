//! A estimativa local dos tokens de entrada de um request, sem falar com o provider.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::message;
use serde_json::{Value, json};
use trama_core::Role;
use trama_llm::{Request, ToolChoice, ToolDefinition};

/// A estimativa de um request com uma pergunta de `text`.
fn estimate(text: &str) -> u64 {
    let mut request = Request::new(
        "claude-opus-5-5",
        vec![message(Role::User, "Oi"), message(Role::User, text)],
        8192,
    );
    request.system = Some("Você é o Trama.".to_owned());
    request.estimated_input_tokens()
}

#[test]
fn every_four_bytes_of_the_request_count_as_one_token() {
    let base = estimate("");

    assert_eq!(estimate(&"a".repeat(4000)) - base, 1000);
    // "ã" tem 2 bytes: conta o byte, não o caractere.
    assert_eq!(estimate(&"ã".repeat(2000)) - base, 1000);
}

#[test]
fn the_estimate_grows_in_whole_tokens_one_every_four_bytes() {
    let estimates: Vec<u64> = (0..=8).map(|bytes| estimate(&"a".repeat(bytes))).collect();

    let steps: Vec<u64> = estimates.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(steps.iter().sum::<u64>(), 2, "{estimates:?}");
    assert_eq!(
        steps.iter().filter(|&&step| step == 1).count(),
        2,
        "{estimates:?}"
    );
}

fn read_file_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "path": { "type": "string" } },
        "required": ["path"]
    })
}

/// Um request com a tool `read_file`, descrita por `description`.
fn with_tool(description: &str) -> Request {
    let mut request = Request::new(
        "claude-opus-5-5",
        vec![message(Role::User, "Leia o src/main.rs")],
        8192,
    );
    request.tools = vec![ToolDefinition {
        name: "read_file".to_owned(),
        description: description.to_owned(),
        input_schema: read_file_schema(),
    }];
    request
}

#[test]
fn the_tools_count_in_the_estimate() {
    let base = with_tool("").estimated_input_tokens();
    let mut bare = with_tool("");
    bare.tools.clear();

    assert!(bare.estimated_input_tokens() < base);
    assert_eq!(
        with_tool(&"a".repeat(4000)).estimated_input_tokens() - base,
        1000
    );
}

#[test]
fn the_request_json_carries_the_tools_and_the_tool_choice() {
    let mut request = with_tool("Lê um arquivo do checkout.");

    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(
        json["tools"],
        json!([{
            "name": "read_file",
            "description": "Lê um arquivo do checkout.",
            "input_schema": read_file_schema(),
        }])
    );
    assert_eq!(json["tool_choice"], "auto");

    request.tool_choice = ToolChoice::None;
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["tool_choice"], "none");
}
