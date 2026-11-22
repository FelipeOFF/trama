#![cfg(test)]

//! A sobreposição do Trama ao Claude Agent no `_meta.claudeCode.options` (I49, I58, I60, ADR
//! 0006): a trava do MCP, a camada de flag e o plugin do turno.

use crate::common;

use std::collections::BTreeMap;

use common::{CHECKOUT, FakeAgent, Script, claude_meta, start, within};
use serde_json::json;
use trama_acp::{Agent, ClaudeOverlay, SessionBinding, SessionSetup};
use trama_core::ThreadId;

fn overlay() -> ClaudeOverlay {
    ClaudeOverlay {
        mcp_lock: true,
        hooks: json!({"PreToolUse": [{"matcher": "Bash", "hooks": [
            {"type": "command", "command": "guard"},
        ]}]})
        .as_object()
        .unwrap()
        .clone(),
        disable_all_hooks: Some(false),
        enabled_plugins: BTreeMap::from([
            ("fmt@tools".to_owned(), true),
            ("lint@tools".to_owned(), false),
        ]),
        denied_mcp_servers: vec!["alias".to_owned()],
        disabled_mcpjson_servers: vec!["project".to_owned()],
        allowed_http_hook_urls: Some(vec!["https://hooks.example/*".to_owned()]),
        http_hook_allowed_env_vars: Some(vec!["HOOK_TOKEN".to_owned()]),
        plugins: vec!["/trama-test/instance/files/t/claude-plugin".into()],
    }
}

#[tokio::test]
async fn the_claude_agent_session_carries_the_lock_the_flag_layer_and_the_turn_plugin() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = start(&fake).await;
    let thread = ThreadId::new();
    let setup = SessionSetup::new(thread, CHECKOUT).claude(overlay());

    within(agent.open_session(&setup)).await.unwrap();

    let mut expected = claude_meta(thread);
    let options = &mut expected["claudeCode"]["options"];
    let settings = options["settings"].as_object_mut().unwrap();
    for (key, value) in [
        (
            "hooks",
            json!({"PreToolUse": [{"matcher": "Bash", "hooks": [
                {"type": "command", "command": "guard"},
            ]}]}),
        ),
        ("disableAllHooks", json!(false)),
        (
            "enabledPlugins",
            json!({"fmt@tools": true, "lint@tools": false}),
        ),
        ("deniedMcpServers", json!([{"serverName": "alias"}])),
        ("disabledMcpjsonServers", json!(["project"])),
        ("allowedHttpHookUrls", json!(["https://hooks.example/*"])),
        ("httpHookAllowedEnvVars", json!(["HOOK_TOKEN"])),
    ] {
        settings.insert(key.to_owned(), value);
    }
    options["managedSettings"] = json!({"strictPluginOnlyCustomization": ["mcp"]});
    options["plugins"] = json!([
        {"type": "local", "path": "/trama-test/instance/files/t/claude-plugin"},
    ]);
    assert_eq!(fake.params("session/new")[0]["_meta"], expected);
}

#[tokio::test]
async fn an_empty_overlay_leaves_the_claude_meta_as_it_was() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .expect("session/resume")
            .reply(json!({})),
    );
    let agent = start(&fake).await;
    let thread = ThreadId::new();
    let setup = SessionSetup::new(thread, CHECKOUT).claude(ClaudeOverlay::default());
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: CHECKOUT.into(),
        cursor: None,
    };

    within(agent.resume_session(&setup, &binding))
        .await
        .unwrap();

    assert_eq!(
        fake.params("session/resume")[0]["_meta"],
        claude_meta(thread)
    );
}

#[tokio::test]
async fn a_declared_agent_gets_no_overlay() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT).claude(overlay());

    within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(fake.params("session/new"), [json!({"cwd": CHECKOUT})]);
}
