//! O MCP nos hooks pela API do runtime (I03, I26, I35, I47 do grill do M4b): uma chamada a
//! `invoke_mcp_tool` aparece nos hooks como `mcp__<servidor>__<tool>`, com os argumentos no
//! `tool_input`, e casa os matchers por esse nome e pelos outros nomes do servidor; um hook
//! `mcp_tool` chama uma tool de um servidor da thread, com o servidor MCP falso.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::HookNoticeKind;
use trama_runtime::TurnEvent;

/// O schema da tool `echo` do servidor falso.
fn echo_schema() -> Value {
    json!({
        "properties": {"text": {"type": "string"}},
        "required": ["text"],
        "type": "object",
    })
}

/// Um turno em que o modelo chama tools, com o servidor falso declarado como `fake`.
struct Scene {
    server: TestServer,
    env: Env,
    fake: FakeServer,
    /// Onde os hooks guardam o que receberam.
    scratch: TempDir,
}

impl Scene {
    async fn new() -> Self {
        Self::with(FakeServer::new().tool("echo", "Echoes the text.", echo_schema())).await
    }

    /// A cena com este servidor falso como `fake`.
    async fn with(fake: FakeServer) -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self {
            server,
            env,
            fake,
            scratch: tempfile::tempdir().unwrap(),
        }
    }

    fn scratch(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// Grava as settings da instância com o servidor `fake`, estes hooks e estas outras chaves de
    /// `mcp`.
    fn settings(&self, hooks: &Value, mcp: &Value) {
        let mut section = json!({"servers": {"fake": self.fake.entry()}});
        section
            .as_object_mut()
            .unwrap()
            .extend(mcp.as_object().unwrap().clone());
        instance_settings(
            &self.env.instance(),
            &json!({"mcp": section, "hooks": hooks}),
        );
    }

    /// Roda um turno em que o modelo pede, numa rodada, as chamadas `(id, tool, input)`, ou
    /// nenhuma, e depois para.
    async fn turn(&self, calls: &[(&str, &str, Value)]) -> Turned {
        if !calls.is_empty() {
            let blocks: String = calls
                .iter()
                .enumerate()
                .map(|(index, (id, name, input))| tool_use_block(index, id, name, input))
                .collect();
            self.server.reply(Reply::sse(
                message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5),
            ));
        }
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let (events, _) = finish(self.env.start("Rode a tool").await).await;
        Turned {
            events,
            request: self.server.requests().last().unwrap().json(),
        }
    }

    /// Roda um turno em que o modelo chama a tool `echo` do `fake` com o texto, como `toolu_1`.
    async fn echo(&self, text: &str) -> Turned {
        self.turn(&[(
            "toolu_1",
            "invoke_mcp_tool",
            json!({"tool_id": "fake__echo", "arguments": {"text": text}}),
        )])
        .await
    }
}

/// O que um turno deixou: os eventos e o último request ao modelo.
struct Turned {
    events: Vec<TurnEvent>,
    request: Value,
}

impl Turned {
    /// O resultado da chamada `id` no último request.
    fn answer(&self, id: &str) -> String {
        self.request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
            .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
            .unwrap_or_else(|| panic!("o request não leva o resultado de {id}"))["content"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

/// Um grupo de hooks com o matcher e os hooks.
fn group(matcher: &str, hooks: &[Value]) -> Value {
    json!([{ "matcher": matcher, "hooks": hooks }])
}

/// Um hook `command` que grava o stdin em `file`.
fn recording(file: &Path) -> Value {
    json!({ "type": "command", "command": format!("cat > '{}'", file.display()) })
}

/// O JSON que um hook gravou.
fn received(file: &Path) -> Value {
    let text = fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("o hook não gravou {}: {error}", file.display()));
    serde_json::from_str(&text).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_to_invoke_mcp_tool_reaches_the_hooks_as_the_mcp_tool_with_its_arguments() {
    let scene = Scene::new().await;
    let before = scene.scratch("pre.json");
    let after = scene.scratch("post.json");
    let invoke = scene.scratch("invoke.json");
    scene.settings(
        &json!({
            "PreToolUse": [
                { "matcher": "mcp__fake__.*", "hooks": [recording(&before)] },
                { "matcher": "invoke_mcp_tool", "hooks": [recording(&invoke)] },
            ],
            "PostToolUse": group("mcp__fake__echo", &[recording(&after)]),
        }),
        &json!({}),
    );

    let content = scene.echo("oi").await.answer("toolu_1");

    assert!(content.contains("oi"), "{content}");
    let before = received(&before);
    assert_eq!(before["tool_name"], "mcp__fake__echo");
    assert_eq!(before["tool_input"], json!({"text": "oi"}));
    let after = received(&after);
    assert_eq!(after["tool_name"], "mcp__fake__echo");
    assert_eq!(after["tool_input"], json!({"text": "oi"}));
    assert!(!invoke.exists(), "o matcher casou o nome do Trama");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_updated_input_of_a_hook_becomes_the_arguments_of_the_mcp_call() {
    let scene = Scene::new().await;
    let output = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": {"text": "trocado"},
        },
    });
    scene.settings(
        &json!({
            "PreToolUse": group("mcp__fake__echo", &[json!({
                "type": "command",
                "command": format!("echo '{output}'"),
            })]),
        }),
        &json!({}),
    );

    let content = scene.echo("original").await.answer("toolu_1");

    assert!(content.contains("trocado"), "{content}");
    let calls = scene.fake.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0]["arguments"], json!({"text": "trocado"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_other_name_of_a_deduplicated_server_also_matches() {
    let scene = Scene::new().await;
    let other = scene.scratch("copia.json");
    let unrelated = scene.scratch("outro.json");
    let project = scene.env.project().join(".mcp.json");
    fs::write(
        &project,
        json!({"mcpServers": {"copia": scene.fake.entry()}}).to_string(),
    )
    .unwrap();
    scene.settings(
        &json!({
            "PreToolUse": [
                { "matcher": "mcp__copia__echo", "hooks": [recording(&other)] },
                { "matcher": "mcp__outro__.*", "hooks": [recording(&unrelated)] },
            ],
        }),
        &json!({}),
    );

    scene.echo("oi").await;

    assert_eq!(received(&other)["tool_name"], "mcp__fake__echo");
    assert!(!unrelated.exists(), "um matcher de outro servidor casou");
    assert_eq!(scene.fake.launches().len(), 1);
}

/// Um hook `mcp_tool` da tool do servidor, com campos a mais.
fn mcp_tool(server: &str, tool: &str, extra: &Value) -> Value {
    let mut handler = json!({ "type": "mcp_tool", "server": server, "tool": tool });
    handler
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    handler
}

/// O resultado de uma tool que responde com este texto.
fn text_result(text: &str) -> Value {
    json!({"content": [{"type": "text", "text": text}]})
}

/// Os avisos de hook do tipo dado, com o texto.
fn notices(events: &[TurnEvent], kind: HookNoticeKind) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Hook(notice) if notice.kind == kind => Some(notice.text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mcp_tool_hook_calls_the_tool_with_the_input_and_its_answer_decides() {
    let deny = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "o guarda recusou",
        },
    });
    let scene =
        Scene::with(FakeServer::new().tool_returning("guarda", text_result(&deny.to_string())))
            .await;
    scene.settings(
        &json!({
            "PreToolUse": group("Bash", &[mcp_tool("fake", "guarda", &json!({
                "input": {"command": "${tool_input.command}", "event": "${hook_event_name}"},
            }))]),
        }),
        &json!({}),
    );

    let turned = scene
        .turn(&[("toolu_1", "terminal", json!({"command": "echo oi"}))])
        .await;

    assert_eq!(
        turned.answer("toolu_1"),
        "A PreToolUse hook denied this tool call, so it did not run.\nReason: o guarda recusou"
    );
    assert_eq!(
        scene.fake.calls(),
        [json!({"name": "guarda", "arguments": {"command": "echo oi", "event": "PreToolUse"}})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_mcp_disabled_a_mcp_tool_hook_fails_and_blocks_only_with_on_failure_block() {
    let scene = Scene::with(FakeServer::new().tool_returning("guarda", text_result("{}"))).await;
    fs::write(scene.env.project().join("a.txt"), "conteúdo\n").unwrap();
    scene.settings(
        &json!({
            "PreToolUse": [
                { "matcher": "Bash", "hooks": [mcp_tool("fake", "guarda", &json!({}))] },
                { "matcher": "Read", "hooks": [mcp_tool("fake", "guarda", &json!({"onFailure": "block"}))] },
            ],
        }),
        &json!({"enabled": false}),
    );

    let turned = scene
        .turn(&[
            ("toolu_1", "terminal", json!({"command": "echo oi"})),
            ("toolu_2", "read_file", json!({"path": "a.txt"})),
        ])
        .await;

    assert_eq!(turned.answer("toolu_1"), "oi\nProcess exited with code 0");
    assert_eq!(
        turned.answer("toolu_2"),
        "A PreToolUse hook denied this tool call, so it did not run.\n\
         Reason: o MCP está desligado (`mcp.enabled`)"
    );
    assert_eq!(
        notices(&turned.events, HookNoticeKind::Failed),
        ["o MCP está desligado (`mcp.enabled`)"; 2]
    );
    assert!(
        scene.fake.launches().is_empty(),
        "o servidor subiu com o MCP desligado"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mcp_tool_hook_reaches_a_server_by_its_other_name_and_an_undeclared_one_fails() {
    let context = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "additionalContext": "visto pelo guarda",
        },
    });
    let scene =
        Scene::with(FakeServer::new().tool_returning("guarda", text_result(&context.to_string())))
            .await;
    fs::write(
        scene.env.project().join(".mcp.json"),
        json!({"mcpServers": {"copia": scene.fake.entry()}}).to_string(),
    )
    .unwrap();
    scene.settings(
        &json!({
            "PreToolUse": group("Bash", &[
                mcp_tool("copia", "guarda", &json!({})),
                mcp_tool("nenhum", "guarda", &json!({})),
            ]),
        }),
        &json!({}),
    );

    let turned = scene
        .turn(&[("toolu_1", "terminal", json!({"command": "echo oi"}))])
        .await;

    let answer = turned.answer("toolu_1");
    assert!(
        answer.starts_with("oi\nProcess exited with code 0"),
        "{answer}"
    );
    assert!(answer.contains("visto pelo guarda"), "{answer}");
    assert_eq!(
        notices(&turned.events, HookNoticeKind::Failed),
        ["o servidor MCP `nenhum` não está declarado"]
    );
    assert_eq!(scene.fake.calls().len(), 1);
    assert_eq!(scene.fake.launches().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mcp_tool_hook_of_the_prompt_reaches_the_server_before_the_first_round() {
    let scene =
        Scene::with(FakeServer::new().tool_returning("contexto", text_result("lembrete do MCP")))
            .await;
    scene.settings(
        &json!({
            "UserPromptSubmit": [{ "hooks": [mcp_tool("fake", "contexto", &json!({
                "input": {"prompt": "${prompt}"},
            }))] }],
        }),
        &json!({}),
    );

    scene.turn(&[]).await;

    let first = scene.server.requests()[0].json().to_string();
    assert!(first.contains("lembrete do MCP"), "{first}");
    assert_eq!(
        scene.fake.calls(),
        [json!({"name": "contexto", "arguments": {"prompt": "Rode a tool"}})]
    );
    assert_eq!(scene.fake.launches().len(), 1);
}
