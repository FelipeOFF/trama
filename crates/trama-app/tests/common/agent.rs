//! The fake ACP agent of trama-acp, for the app's tests of the agent's requests: the launcher that
//! `TRAMA_CLAUDE_ACP_EXECUTABLE` points to, the steps each process it starts follows and the
//! answers it got. The binary `trama-acp-fake-agent` is built beside the tests.

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::xprotect;

/// The agent's steps up to the turn of the session `sess-1`: the handshake of the Claude Agent,
/// the session with its model option and the prompt taken.
pub fn turn_steps() -> Vec<Value> {
    vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {}},
        }}),
        json!({"expect": "session/new"}),
        json!({"reply": {"sessionId": "sess-1", "configOptions": [{
            "configId": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": "default", "options": [{"value": "default", "name": "Default"}],
        }]}}),
        json!({"expect": "session/prompt"}),
        json!({"reply": {"messageId": "person-1"}}),
    ]
}

/// The step that sends the agent's request to the app, without waiting for the answer.
pub fn request(id: &Value, method: &str, params: Value) -> Value {
    json!({"request": {"id": id, "method": method, "params": params}})
}

/// The steps that wait for the app's answer to the request, then end the turn.
pub fn answered_then_idle(id: &Value) -> [Value; 2] {
    [
        json!({"response": id}),
        json!({"notify": {"method": "session/update", "params": {"sessionId": "sess-1",
            "update": {"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}}}}),
    ]
}

/// The fake agent, with the steps of the one process the turn starts.
pub struct FakeAgent {
    dir: TempDir,
}

impl FakeAgent {
    pub fn new(steps: Vec<Value>) -> Self {
        Self::launches(vec![steps])
    }

    /// The fake agent, with the steps of each process it starts, in order.
    pub fn launches(launches: Vec<Vec<Value>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("script.json"),
            serde_json::to_vec(&json!(launches)).unwrap(),
        )
        .unwrap();
        let exe = std::env::current_exe().unwrap();
        let binary = exe
            .parent()
            .and_then(|deps| deps.parent())
            .unwrap()
            .join("trama-acp-fake-agent");
        assert!(binary.is_file(), "build trama-acp-fake-agent first");
        let fake = Self { dir };
        xprotect::known_executable(&fake.executable(), &xprotect::fake_agent_launcher(&binary));
        fake
    }

    /// What `TRAMA_CLAUDE_ACP_EXECUTABLE` points to.
    pub fn executable(&self) -> PathBuf {
        self.dir.path().join("claude-agent-acp")
    }

    /// The answers the app gave to the request `id`, in order.
    pub fn answers(&self, id: &Value) -> Vec<Value> {
        let text = fs::read_to_string(self.dir.path().join("received-0.jsonl")).unwrap_or_default();
        text.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|message| message.get("method").is_none() && message["id"] == *id)
            .map(|message| message["result"].clone())
            .collect()
    }
}
