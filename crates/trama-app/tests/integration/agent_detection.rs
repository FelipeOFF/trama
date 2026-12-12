//! Startup login detection through the host that owns the app runtime.

#![allow(clippy::unwrap_used)]

use serde_json::json;
use trama_runtime::{InstanceEvent, LoginState};

use crate::common::{Env, PATIENCE, agent::FakeAgent};

#[test]
fn starting_detection_on_the_host_checks_the_enabled_agents_login() {
    let agent = FakeAgent::new(vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {}, "auth": {"status": {}}},
        }}),
        json!({"expect": "auth/status"}),
        json!({"reply": {"state": "authenticated"}}),
    ]);
    let env = Env::with_agent(&agent);
    let mut events = env.runtime().subscribe();

    env.host.detect_agents();

    env.tokio.block_on(async {
        tokio::time::timeout(PATIENCE, async {
            loop {
                if events.recv().await.unwrap() == InstanceEvent::AgentsChanged
                    && env.runtime().agent_states().unwrap().iter().any(|agent| {
                        agent.id == "claude-agent" && agent.login == LoginState::SignedIn
                    })
                {
                    break;
                }
            }
        })
        .await
        .unwrap();
    });
}
