//! O agente falso (`src/bin/fake_agent`) visto dos testes: o roteiro, o comando que o sobe e as
//! mensagens que ele recebeu.

use std::path::PathBuf;

use serde_json::{Value, json};
use tempfile::TempDir;
use trama_acp::AgentCommand;

/// O roteiro do agente falso, passo a passo. Cada método acrescenta passos no fim.
#[derive(Debug, Clone, Default)]
pub struct Script {
    steps: Vec<Value>,
}

impl Script {
    pub fn new() -> Self {
        Script::default()
    }

    /// Espera a próxima mensagem com este método; um pedido vira o pedido corrente.
    pub fn expect(self, method: &str) -> Self {
        self.step(json!({"expect": method}))
    }

    /// Responde ao pedido corrente com este `result`.
    pub fn reply(self, result: Value) -> Self {
        self.step(json!({"reply": result}))
    }

    /// Responde ao pedido corrente com um erro JSON-RPC.
    pub fn fail(self, code: i64, message: &str) -> Self {
        self.step(json!({"fail": {"code": code, "message": message}}))
    }

    /// Manda uma notificação ao cliente.
    pub fn notify(self, method: &str, params: Value) -> Self {
        self.step(json!({"notify": {"method": method, "params": params}}))
    }

    /// Manda um `session/update` da sessão.
    pub fn update(self, session: &str, update: Value) -> Self {
        self.notify(
            "session/update",
            json!({"sessionId": session, "update": update}),
        )
    }

    /// Um `state_update` `running` da sessão.
    pub fn running(self, session: &str) -> Self {
        self.update(
            session,
            json!({"sessionUpdate": "state_update", "state": "running"}),
        )
    }

    /// Um `state_update` `idle` da sessão com o motivo de parada, ou sem motivo.
    pub fn idle(self, session: &str, stop_reason: Option<&str>) -> Self {
        let mut update = json!({"sessionUpdate": "state_update", "state": "idle"});
        if let Some(stop_reason) = stop_reason {
            update["stopReason"] = json!(stop_reason);
        }
        self.update(session, update)
    }

    /// Manda um pedido ao cliente, sem esperar a resposta.
    pub fn request(self, id: Value, method: &str, params: Value) -> Self {
        self.step(json!({"request": {"id": id, "method": method, "params": params}}))
    }

    /// Espera a resposta do cliente ao pedido `id`.
    pub fn response(self, id: Value) -> Self {
        self.step(json!({"response": id}))
    }

    /// O processo morre com este código.
    pub fn exit(self, code: u8) -> Self {
        self.step(json!({"exit": code}))
    }

    /// Responde o `initialize` com o ACP v2 e só as sessões básicas.
    pub fn handshake(self) -> Self {
        self.handshake_with(json!({"session": {}}))
    }

    /// Responde o `initialize` com o ACP v2 e estas `capabilities`.
    pub fn handshake_with(self, capabilities: Value) -> Self {
        self.expect("initialize").reply(json!({
            "protocolVersion": 2,
            "info": {"name": "fake-agent", "version": "0.0.0"},
            "capabilities": capabilities,
        }))
    }

    /// Abre a sessão `session` no `session/new`.
    pub fn new_session(self, session: &str) -> Self {
        self.expect("session/new")
            .reply(json!({"sessionId": session}))
    }

    /// Aceita o próximo `session/prompt`, com o id da mensagem da pessoa.
    pub fn accept_prompt(self, message_id: &str) -> Self {
        self.expect("session/prompt")
            .reply(json!({"messageId": message_id}))
    }

    fn step(mut self, step: Value) -> Self {
        self.steps.push(step);
        self
    }
}

/// O agente falso pronto para subir: o roteiro gravado num diretório temporário, onde ele grava
/// o registro do que recebe.
#[derive(Debug)]
pub struct FakeAgent {
    dir: TempDir,
}

impl FakeAgent {
    pub fn new(script: Script) -> Self {
        Self::write(&script.steps)
    }

    /// O agente falso que, a cada vez que sobe com o mesmo comando, segue o próximo roteiro.
    pub fn relaunching(scripts: impl IntoIterator<Item = Script>) -> Self {
        let launches: Vec<Vec<Value>> = scripts.into_iter().map(|script| script.steps).collect();
        Self::write(&launches)
    }

    fn write(script: &impl serde::Serialize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let steps = serde_json::to_vec_pretty(script).unwrap();
        std::fs::write(dir.path().join("script.json"), steps).unwrap();
        FakeAgent { dir }
    }

    /// O comando que sobe o agente falso com este roteiro.
    pub fn command(&self) -> AgentCommand {
        AgentCommand::new(env!("CARGO_BIN_EXE_trama-acp-fake-agent"))
            .arg(self.dir.path().join("script.json"))
            .arg(self.record())
    }

    /// Um script de shell que sobe o agente falso com este roteiro, como o executável de uma
    /// instalação.
    pub fn launcher(&self) -> String {
        format!(
            "#!/bin/sh\nexec '{}' '{}' '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_trama-acp-fake-agent"),
            self.dir.path().join("script.json").display(),
            self.record().display(),
        )
    }

    /// Todas as mensagens que o agente recebeu até agora, em ordem.
    pub fn received(&self) -> Vec<Value> {
        let Ok(text) = std::fs::read_to_string(self.record()) else {
            return Vec::new();
        };
        // Uma linha sem o fim ainda está sendo escrita pelo agente.
        text.split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// Os `params` de cada mensagem recebida com este método, em ordem.
    pub fn params(&self, method: &str) -> Vec<Value> {
        self.received()
            .into_iter()
            .filter(|message| message["method"] == method)
            .map(|message| message["params"].clone())
            .collect()
    }

    /// As respostas que o cliente deu ao pedido `id`, em ordem: o `result`, ou `{"error": …}`.
    pub fn answers(&self, id: &Value) -> Vec<Value> {
        self.received()
            .into_iter()
            .filter(|message| message.get("method").is_none() && message["id"] == *id)
            .map(|message| match message.get("result") {
                Some(result) => result.clone(),
                None => json!({"error": message["error"]}),
            })
            .collect()
    }

    fn record(&self) -> PathBuf {
        self.dir.path().join("received.jsonl")
    }
}
