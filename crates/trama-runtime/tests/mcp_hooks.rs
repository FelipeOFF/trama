//! O MCP nos hooks pela API do runtime (I03, I26, I35, I47 do grill do M4b): uma chamada a
//! `invoke_mcp_tool` aparece nos hooks como `mcp__<servidor>__<tool>`, com os argumentos no
//! `tool_input`, e casa os matchers por esse nome e pelos outros nomes do servidor.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::mcp::{FakeServer, instance_settings};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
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
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self {
            server,
            env,
            fake: FakeServer::new().tool("echo", "Echoes the text.", echo_schema()),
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

    /// Roda um turno em que o modelo chama a tool com o input e depois para, e devolve os eventos
    /// e o resultado que o modelo recebeu.
    async fn turn(&self, name: &str, input: &Value) -> (Vec<TurnEvent>, String) {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", name, input)
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let (events, _) = finish(self.env.start("Rode a tool").await).await;
        let request = self.server.requests().last().unwrap().json();
        let block = &request["messages"].as_array().unwrap().last().unwrap()["content"][0];
        (
            events,
            block["content"].as_str().unwrap_or_default().to_owned(),
        )
    }

    /// Roda um turno em que o modelo chama a tool `echo` do `fake` com o texto.
    async fn echo(&self, text: &str) -> (Vec<TurnEvent>, String) {
        self.turn(
            "invoke_mcp_tool",
            &json!({"tool_id": "fake__echo", "arguments": {"text": text}}),
        )
        .await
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

    let (_, content) = scene.echo("oi").await;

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

    let (_, content) = scene.echo("original").await;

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
