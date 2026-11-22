//! O agente falso (`tests/support/fake_agent.rs`) visto dos testes: o roteiro, o comando que o sobe e as
//! mensagens que ele recebeu.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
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
        Self::default()
    }

    /// Espera a próxima mensagem com este método; um pedido vira o pedido corrente.
    pub fn expect(self, method: &str) -> Self {
        self.step(json!({"expect": method}))
    }

    /// Responde ao pedido corrente com este `result`.
    pub fn reply(self, result: Value) -> Self {
        self.step(json!({"reply": result}))
    }

    pub fn save_request(self, name: &str) -> Self {
        self.step(json!({"save_request": name}))
    }

    pub fn reply_saved(self, name: &str, result: Value) -> Self {
        self.step(json!({"reply_saved": {"name": name, "result": result}}))
    }

    /// Responde ao pedido corrente com um erro JSON-RPC.
    pub fn fail(self, code: i64, message: &str) -> Self {
        self.step(json!({"fail": {"code": code, "message": message}}))
    }

    /// Responde ao pedido corrente com um erro JSON-RPC com `data`.
    pub fn fail_with_data(self, code: i64, message: &str, data: Value) -> Self {
        self.step(json!({"fail": {"code": code, "message": message, "data": data}}))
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

    /// Escreve este texto no stderr.
    pub fn stderr(self, text: &str) -> Self {
        self.step(json!({"stderr": text}))
    }

    /// Sobe este comando como filho do agente; o pid dele aparece em [`FakeAgent::spawned`].
    pub fn spawn(self, command: &[&str]) -> Self {
        self.step(json!({"spawn": command}))
    }

    /// Copia para `to` o arquivo que a variável `var` do ambiente do agente aponta, como ele está
    /// agora.
    pub fn copy_env_file(self, var: &str, to: &std::path::Path) -> Self {
        self.step(json!({"copy_env_file": {"var": var, "to": to}}))
    }

    /// Responde ao `initialize` corrente com o ACP v2 e só as sessões básicas.
    pub fn initialized(self) -> Self {
        self.initialized_with(json!({"session": {}}))
    }

    /// Responde ao `initialize` corrente com o ACP v2 e estas `capabilities`.
    pub fn initialized_with(self, capabilities: Value) -> Self {
        self.reply(json!({
            "protocolVersion": 2,
            "info": {"name": "fake-agent", "version": "0.0.0"},
            "capabilities": capabilities,
        }))
    }

    /// Responde o `initialize` com o ACP v2 e só as sessões básicas.
    pub fn handshake(self) -> Self {
        self.handshake_with(json!({"session": {}}))
    }

    /// Responde o `initialize` com o ACP v2 e estas `capabilities`.
    pub fn handshake_with(self, capabilities: Value) -> Self {
        self.expect("initialize").initialized_with(capabilities)
    }

    /// Responde ao `initialize` corrente com o ACP v1, como um agente que não fala o v2.
    pub fn initialized_v1(self, capabilities: Value) -> Self {
        self.reply(json!({
            "protocolVersion": 1,
            "agentInfo": {"name": "agy", "version": "1.5.0"},
            "agentCapabilities": capabilities,
            "authMethods": [],
        }))
    }

    /// Responde o `initialize` com o ACP v1 e as capabilities padrão dele.
    pub fn handshake_v1(self) -> Self {
        self.expect("initialize").initialized_v1(json!({}))
    }

    /// Responde o `prompt` corrente do ACP v1 com o fim do turno.
    pub fn stop(self, stop_reason: &str) -> Self {
        self.reply(json!({"stopReason": stop_reason}))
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

/// O agente falso pronto para subir: os roteiros gravados num diretório temporário, onde ele grava
/// o que recebe.
#[derive(Debug)]
pub struct FakeAgent {
    dir: TempDir,
}

/// Como um processo do agente falso subiu.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Launch {
    pub pid: u32,
    pub pgid: i32,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl FakeAgent {
    /// Um agente que sobe uma vez, com este roteiro.
    pub fn new(script: Script) -> Self {
        Self::relaunching([script])
    }

    /// Um agente que só fala o ACP v1: o primeiro processo responde ao `initialize` do v2 com o
    /// v1, e o Trama sobe outro, que segue o roteiro desde o `initialize` do v1.
    pub fn v1(script: Script) -> Self {
        Self::relaunching([Script::new().handshake_v1(), script])
    }

    /// Um agente que sobe uma vez por roteiro, com o mesmo comando: o primeiro processo segue o
    /// primeiro, o que o substitui segue o segundo, e assim por diante.
    pub fn relaunching(scripts: impl IntoIterator<Item = Script>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let launches: Vec<Vec<Value>> = scripts.into_iter().map(|script| script.steps).collect();
        let launches = serde_json::to_vec_pretty(&launches).unwrap();
        std::fs::write(dir.path().join("script.json"), launches).unwrap();
        Self { dir }
    }

    /// O comando que sobe o agente falso com estes roteiros, no papel do Claude Agent.
    pub fn command(&self) -> AgentCommand {
        self.declared_command().claude_agent()
    }

    /// O comando que sobe o agente falso como um agente declarado nas settings, que não é o
    /// Claude Agent.
    pub fn declared_command(&self) -> AgentCommand {
        AgentCommand::new(env!("CARGO_BIN_EXE_trama-acp-fake-agent")).arg(self.dir.path())
    }

    /// Um script de shell que sobe o agente falso com estes roteiros, como o executável de uma
    /// instalação.
    pub fn launcher(&self) -> String {
        format!(
            "#!/bin/sh\nexec '{}' '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_trama-acp-fake-agent"),
            self.dir.path().display(),
        )
    }

    /// Um executável que sobe o agente falso com estes roteiros, sem esperar a varredura do
    /// `XProtect`: um symlink na pasta dos roteiros para o lançador conhecido.
    pub fn known_launcher(&self) -> PathBuf {
        let launcher = self.dir.path().join("claude-agent-acp");
        let binary = Path::new(env!("CARGO_BIN_EXE_trama-acp-fake-agent"));
        super::xprotect::known_executable(&launcher, &super::xprotect::fake_agent_launcher(binary));
        launcher
    }

    /// Os processos que subiram até agora, em ordem.
    pub fn launched(&self) -> Vec<Launch> {
        (0..)
            .map_while(|n| std::fs::read(self.dir.path().join(format!("launch-{n}.json"))).ok())
            .map(|bytes| serde_json::from_slice(&bytes).unwrap())
            .collect()
    }

    /// Todas as mensagens que os processos do agente receberam até agora, em ordem.
    pub fn received(&self) -> Vec<Value> {
        (0..self.launched().len())
            .flat_map(|n| self.received_by(n))
            .collect()
    }

    /// As mensagens que o processo `n` recebeu até agora, em ordem.
    pub fn received_by(&self, n: usize) -> Vec<Value> {
        let path = self.dir.path().join(format!("received-{n}.jsonl"));
        let Ok(text) = std::fs::read_to_string(path) else {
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

    /// Os pids do que o roteiro subiu com `spawn`, em ordem.
    pub fn spawned(&self) -> Vec<u32> {
        let Ok(text) = std::fs::read_to_string(self.dir.path().join("spawned")) else {
            return Vec::new();
        };
        text.lines().map(|line| line.parse().unwrap()).collect()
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
}
