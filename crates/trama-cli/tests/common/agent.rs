//! O agente ACP falso do `trama-acp` para o `trama`: os roteiros de cada processo, o executável
//! que o `TRAMA_CLAUDE_ACP_EXECUTABLE` aponta e o que ele recebeu.
//!
//! O binário `trama-acp-fake-agent` é compilado pelo `cargo test --workspace` ao lado do `trama`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tempfile::TempDir;

fn binary() -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_trama")).with_file_name("trama-acp-fake-agent");
    assert!(
        path.is_file(),
        "o agente falso não está em {}: rode os testes com --workspace",
        path.display()
    );
    path
}

/// O agente falso com um roteiro por processo que sobe.
pub struct ClaudeAgent {
    dir: TempDir,
}

impl ClaudeAgent {
    /// O agente com estes roteiros, em JSON: uma lista de passos por processo.
    pub fn new(launches: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("script.json"), launches.to_string()).unwrap();
        let launcher = dir.path().join("claude-agent-acp");
        fs::write(
            &launcher,
            format!(
                "#!/bin/sh\nexec '{}' '{}' \"$@\"\n",
                binary().display(),
                dir.path().display()
            ),
        )
        .unwrap();
        let mut permissions = fs::metadata(&launcher).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
        fs::set_permissions(&launcher, permissions).unwrap();
        Self { dir }
    }

    /// O executável que sobe o agente.
    pub fn executable(&self) -> PathBuf {
        self.dir.path().join("claude-agent-acp")
    }

    /// As mensagens que o primeiro processo recebeu, em ordem.
    pub fn received(&self) -> Vec<Value> {
        let text = fs::read_to_string(self.dir.path().join("received-0.jsonl")).unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// O começo de um turno no Claude Agent: o `initialize`, a sessão `sess-1` no modelo `default` e
/// o prompt aceito.
pub fn turn_start() -> Vec<Value> {
    vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {}},
        }}),
        json!({"expect": "session/new"}),
        json!({"reply": {"sessionId": "sess-1", "configOptions": [{
            "configId": "model", "name": "Modelo", "category": "model",
            "type": "select", "currentValue": "default",
            "options": [{"value": "default", "name": "Padrão"}],
        }]}}),
        json!({"expect": "session/prompt"}),
        json!({"reply": {"messageId": "pessoa-1"}}),
    ]
}

/// Um `session/update` da sessão `sess-1`.
pub fn update(update: Value) -> Value {
    json!({"notify": {
        "method": "session/update",
        "params": {"sessionId": "sess-1", "update": update},
    }})
}

/// Um pedaço de texto da mensagem `message` do agente.
pub fn chunk(message: &str, text: &str) -> Value {
    update(json!({
        "sessionUpdate": "agent_message_chunk",
        "messageId": message,
        "content": {"type": "text", "text": text},
    }))
}

/// O `idle` da sessão com o motivo de parada.
pub fn idle(stop_reason: &str) -> Value {
    update(json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": stop_reason}))
}
