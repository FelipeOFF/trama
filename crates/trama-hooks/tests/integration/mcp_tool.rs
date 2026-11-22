//! O hook `mcp_tool` pela API do motor (I03, I35 do grill do M4b;
//! `docs/research/m4b-claude-code-hooks.md` §3.5): o hook chama a tool pela interface de MCP da
//! sessão, com os `${caminho}` do `input` trocados pela entrada do hook, e a resposta segue o
//! contrato de um `command`, com um MCP falso no lugar do runtime.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::sync::{Arc, Mutex};

use common::{Bench, block, firing, notices, tool, within};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use trama_core::{HookEvent, HookNoticeKind};
use trama_hooks::{Decision, McpAnswer, McpRequest, McpSource, Refusal, Session};

/// Um MCP falso: guarda cada chamada e responde sempre a mesma coisa, ou nunca responde.
#[derive(Clone)]
struct FakeMcp {
    calls: Arc<Mutex<Vec<McpRequest>>>,
    answer: Option<Result<McpAnswer, String>>,
}

impl FakeMcp {
    fn answering(text: &str) -> Self {
        Self::replying(Ok(McpAnswer {
            text: text.to_owned(),
            is_error: false,
        }))
    }

    fn replying(answer: Result<McpAnswer, String>) -> Self {
        Self {
            calls: Arc::default(),
            answer: Some(answer),
        }
    }

    /// Um MCP que nunca responde.
    fn silent() -> Self {
        Self {
            calls: Arc::default(),
            answer: None,
        }
    }

    fn source(&self) -> McpSource {
        let fake = self.clone();
        Arc::new(move |request| {
            fake.calls.lock().unwrap().push(request);
            let answer = fake.answer.clone();
            Box::pin(async move {
                match answer {
                    Some(answer) => answer,
                    None => std::future::pending().await,
                }
            })
        })
    }

    fn calls(&self) -> Vec<McpRequest> {
        self.calls.lock().unwrap().clone()
    }

    fn session(&self, bench: &Bench) -> Session {
        Session {
            mcp: Some(self.source()),
            ..bench.session()
        }
    }
}

/// Um handler `mcp_tool` da tool `tool` do servidor `server`, com campos a mais.
fn mcp_tool(server: &str, tool: &str, extra: &Value) -> Value {
    let mut handler = json!({ "type": "mcp_tool", "server": server, "tool": tool });
    handler
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    handler
}

/// O `PreToolUse` de uma chamada do `Read` com o caminho.
fn read(path: &str) -> trama_hooks::Firing {
    tool(
        HookEvent::PreToolUse,
        "Read",
        &json!({ "file_path": path, "limit": 10, "flags": ["a", "b"] }),
    )
}

#[tokio::test]
async fn the_tool_gets_the_input_with_each_path_taken_from_the_input_of_the_hook() {
    let bench = Bench::new();
    let mcp = FakeMcp::answering("");
    let input = json!({
        "path": "${tool_input.file_path}",
        "said": "lendo ${tool_input.file_path} no ${hook_event_name}",
        "nested": ["${tool_name}", { "limit": "${tool_input.limit}" }],
        "flags": "${tool_input.flags}",
        "first": "${tool_input.flags.0}",
        "whole": "${tool_input}",
        "missing": "[${tool_input.nada}]",
        "kept": 3,
        "literal": "$tool_name e ${não é caminho}",
    });
    let hooks = block(
        HookEvent::PreToolUse,
        Some("Read"),
        &[mcp_tool("validador", "confere", &json!({ "input": input }))],
    );

    let outcome = bench
        .fire_in(&mcp.session(&bench), &hooks, &read("/x/a.rs"))
        .await;

    assert_eq!(outcome.refusal, None);
    let calls = mcp.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].server.as_str(), calls[0].tool.as_str()),
        ("validador", "confere")
    );
    let whole = json!({ "file_path": "/x/a.rs", "limit": 10, "flags": ["a", "b"] }).to_string();
    assert_eq!(
        Value::Object(calls[0].arguments.clone()),
        json!({
            "path": "/x/a.rs",
            "said": "lendo /x/a.rs no PreToolUse",
            "nested": ["Read", { "limit": "10" }],
            "flags": "[\"a\",\"b\"]",
            "first": "a",
            "whole": whole,
            "missing": "[]",
            "kept": 3,
            "literal": "$tool_name e ${não é caminho}",
        })
    );
}

#[tokio::test]
async fn without_input_the_tool_gets_no_arguments() {
    let bench = Bench::new();
    let mcp = FakeMcp::answering("");
    let hooks = block(
        HookEvent::UserPromptSubmit,
        None,
        &[mcp_tool("s", "t", &json!({}))],
    );

    bench
        .fire_in(
            &mcp.session(&bench),
            &hooks,
            &firing(HookEvent::UserPromptSubmit, None),
        )
        .await;

    assert_eq!(mcp.calls()[0].arguments, Map::new());
}

#[tokio::test]
async fn the_text_of_the_answer_decides_as_the_stdout_of_a_command() {
    let bench = Bench::new();
    let deny = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "o validador recusou",
        },
    });
    let hooks = block(
        HookEvent::PreToolUse,
        None,
        &[mcp_tool("s", "t", &json!({}))],
    );

    let refused = bench
        .fire_in(
            &FakeMcp::answering(&deny.to_string()).session(&bench),
            &hooks,
            &read("a"),
        )
        .await;
    let prompt = bench
        .fire_in(
            &FakeMcp::answering("hoje é sexta\n").session(&bench),
            &block(
                HookEvent::UserPromptSubmit,
                None,
                &[mcp_tool("s", "t", &json!({}))],
            ),
            &firing(HookEvent::UserPromptSubmit, None),
        )
        .await;

    assert_eq!(
        refused.refusal,
        Some(Refusal {
            decision: Decision::Deny,
            reason: "o validador recusou".to_owned(),
        })
    );
    assert_eq!(prompt.context, ["hoje é sexta"]);
    assert_eq!(prompt.notices[0].hook, "s/t");
}

#[tokio::test]
async fn an_answer_with_is_error_is_a_failure_that_blocks_only_with_on_failure_block() {
    let bench = Bench::new();
    let mcp = FakeMcp::replying(Ok(McpAnswer {
        text: "arquivo proibido".to_owned(),
        is_error: true,
    }));
    let session = mcp.session(&bench);
    let hooks = |extra: &Value| block(HookEvent::PreToolUse, None, &[mcp_tool("s", "t", extra)]);

    let lets_through = bench
        .fire_in(&session, &hooks(&json!({})), &read("a"))
        .await;
    let blocks = bench
        .fire_in(
            &session,
            &hooks(&json!({ "onFailure": "block" })),
            &read("a"),
        )
        .await;

    let failed = (
        HookNoticeKind::Failed,
        "a tool MCP respondeu com erro: arquivo proibido".to_owned(),
    );
    assert_eq!(lets_through.refusal, None);
    assert_eq!(notices(&lets_through), std::slice::from_ref(&failed));
    assert_eq!(
        blocks.refusal.as_ref().map(|refusal| refusal.decision),
        Some(Decision::Deny)
    );
    assert_eq!(notices(&blocks)[0], failed);
}

#[tokio::test]
async fn an_error_without_text_still_says_the_tool_failed() {
    let bench = Bench::new();
    let mcp = FakeMcp::replying(Ok(McpAnswer {
        text: "  ".to_owned(),
        is_error: true,
    }));
    let hooks = block(
        HookEvent::PreToolUse,
        None,
        &[mcp_tool("s", "t", &json!({}))],
    );

    let outcome = bench
        .fire_in(&mcp.session(&bench), &hooks, &read("a"))
        .await;

    assert_eq!(
        notices(&outcome),
        [(
            HookNoticeKind::Failed,
            "a tool MCP respondeu com erro".to_owned()
        )]
    );
}

#[tokio::test]
async fn an_unavailable_server_or_no_mcp_at_all_is_a_failure_of_the_hook() {
    let bench = Bench::new();
    let mcp = FakeMcp::replying(Err("o MCP está desligado (`mcp.enabled`)".to_owned()));
    let hooks = block(
        HookEvent::PreToolUse,
        None,
        &[mcp_tool("s", "t", &json!({ "onFailure": "block" }))],
    );

    let unavailable = bench
        .fire_in(&mcp.session(&bench), &hooks, &read("a"))
        .await;
    let without = bench.fire(&hooks, &read("a")).await;

    assert_eq!(
        unavailable.refusal,
        Some(Refusal {
            decision: Decision::Deny,
            reason: "o MCP está desligado (`mcp.enabled`)".to_owned(),
        })
    );
    assert_eq!(
        notices(&without),
        [
            (
                HookNoticeKind::Failed,
                "nenhum servidor MCP está ao alcance deste hook".to_owned()
            ),
            (
                HookNoticeKind::Blocked,
                "nenhum servidor MCP está ao alcance deste hook".to_owned()
            ),
        ]
    );
}

#[tokio::test]
async fn a_tool_that_does_not_answer_in_time_is_cancelled_and_lets_the_action_go() {
    let bench = Bench::new();
    let mcp = FakeMcp::silent();
    let hooks = block(
        HookEvent::PreToolUse,
        None,
        &[mcp_tool("s", "t", &json!({ "timeout": 0.05 }))],
    );

    let outcome = within(bench.fire_in(&mcp.session(&bench), &hooks, &read("a"))).await;

    assert_eq!(outcome.refusal, None);
    assert_eq!(
        notices(&outcome),
        [(
            HookNoticeKind::Failed,
            "passou de 0.05 s e foi cancelado".to_owned()
        )]
    );
}

#[tokio::test]
async fn cancelling_the_event_stops_waiting_for_the_tool() {
    let bench = Bench::new();
    let mcp = FakeMcp::silent();
    let hooks = common::hooks_of(&block(
        HookEvent::PreToolUse,
        None,
        &[mcp_tool("s", "t", &json!({}))],
    ));
    let cancel = CancellationToken::new();
    cancel.cancel();

    let outcome = within(
        bench
            .engine
            .fire(&hooks, &mcp.session(&bench), &read("a"), &cancel),
    )
    .await;

    assert!(outcome.interrupted);
}
