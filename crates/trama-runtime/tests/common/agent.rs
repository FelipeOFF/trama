//! O agente ACP falso do `trama-acp` visto dos testes do runtime: o roteiro de cada processo que
//! sobe, o executável que o sobe pelo `TRAMA_CLAUDE_ACP_EXECUTABLE` e o que ele recebeu.
//!
//! O binário `trama-acp-fake-agent` é compilado pelo `cargo test --workspace` ao lado dos testes.

use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};
use tempfile::TempDir;
use trama_runtime::{Instance, Options, Runtime};

use super::{Env, KEY, TestServer};

/// O binário do agente falso, na pasta dos binários do teste.
fn binary() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe
        .parent()
        .and_then(|deps| deps.parent())
        .unwrap()
        .join("trama-acp-fake-agent");
    assert!(
        path.is_file(),
        "o agente falso não está em {}: rode os testes com --workspace",
        path.display()
    );
    path
}

/// O `trama-env` dos testes, o binário `trama-runtime-env-server`, na pasta dos binários do
/// teste, ao lado do `trama-remote`.
pub fn environment_server() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe
        .parent()
        .and_then(|deps| deps.parent())
        .unwrap()
        .join("trama-runtime-env-server");
    assert!(
        path.is_file(),
        "o trama-env dos testes não está em {}",
        path.display()
    );
    path
}

/// O roteiro de um processo do agente falso, passo a passo.
#[derive(Debug, Clone, Default)]
pub struct Script {
    steps: Vec<Value>,
}

impl Script {
    /// O `initialize` de um Claude Agent que fala o ACP v2, só com as sessões básicas.
    pub fn handshake() -> Self {
        Self::handshake_with(json!({"session": {}}))
    }

    /// O `initialize` de um agente que só fala o ACP v1, como o Antigravity CLI. O processo que
    /// recebe o `initialize` do v2 só responde a ele; o Trama sobe outro, que segue o próximo
    /// roteiro desde o `initialize` do v1.
    pub fn handshake_v1() -> Self {
        Self::default().expect("initialize").reply(json!({
            "protocolVersion": 1,
            "agentInfo": {"name": "agy", "version": "1.5.0"},
            "agentCapabilities": {},
        }))
    }

    /// Responde ao `session/prompt` corrente do ACP v1 com o fim do turno.
    pub fn stop(self, stop_reason: &str) -> Self {
        self.reply(json!({"stopReason": stop_reason}))
    }

    /// O `initialize` de um Claude Agent com estas capabilities.
    pub fn handshake_with(capabilities: Value) -> Self {
        Self::default().expect("initialize").reply(json!({
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": capabilities,
        }))
    }

    pub fn expect(self, method: &str) -> Self {
        self.step(json!({"expect": method}))
    }

    pub fn reply(self, result: Value) -> Self {
        self.step(json!({"reply": result}))
    }

    pub fn fail(self, code: i64, message: &str) -> Self {
        self.step(json!({"fail": {"code": code, "message": message}}))
    }

    /// Abre a sessão `session` no `session/new`, com estas config options.
    pub fn new_session(self, session: &str, options: &[Value]) -> Self {
        self.expect("session/new")
            .reply(json!({"sessionId": session, "configOptions": options}))
    }

    /// Aceita o próximo `session/prompt`.
    pub fn accept_prompt(self) -> Self {
        self.expect("session/prompt")
            .reply(json!({"messageId": "pessoa-1"}))
    }

    /// Manda um `session/update` da sessão.
    pub fn update(self, session: &str, update: Value) -> Self {
        self.step(json!({"notify": {
            "method": "session/update",
            "params": {"sessionId": session, "update": update},
        }}))
    }

    /// Um pedaço de texto da mensagem `message` do agente.
    pub fn chunk(self, session: &str, message: &str, text: &str) -> Self {
        self.update(
            session,
            json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": message,
                "content": {"type": "text", "text": text},
            }),
        )
    }

    /// O `idle` da sessão com o motivo de parada.
    pub fn idle(self, session: &str, stop_reason: &str) -> Self {
        self.update(
            session,
            json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": stop_reason}),
        )
    }

    /// Manda um pedido ao cliente, sem esperar a resposta.
    pub fn request(self, id: Value, method: &str, params: Value) -> Self {
        self.step(json!({"request": {"id": id, "method": method, "params": params}}))
    }

    pub fn notify(self, method: &str, params: Value) -> Self {
        self.step(json!({"notify": {"method": method, "params": params}}))
    }

    /// Espera a resposta do cliente ao pedido `id`.
    pub fn response(self, id: Value) -> Self {
        self.step(json!({"response": id}))
    }

    /// Roda este comando como filho do agente, sem esperar.
    pub fn spawn(self, command: &[&str]) -> Self {
        self.step(json!({"spawn": command}))
    }

    /// Roda este comando como filho do agente, sem esperar, segurando a saída dele: o stdout e o
    /// stderr do agente continuam abertos depois de ele sair, até o filho acabar.
    pub fn spawn_holding_output(self, command: &[&str]) -> Self {
        self.step(json!({"spawn_holding_output": command}))
    }

    pub fn wait_for_file(self, path: &std::path::Path) -> Self {
        self.step(json!({"wait_for_file": path}))
    }

    pub fn write_file(self, path: &std::path::Path, content: &str) -> Self {
        self.step(json!({"write_file": {"path": path, "content": content}}))
    }

    pub fn sleep_ms(self, millis: u64) -> Self {
        self.step(json!({"sleep_ms": millis}))
    }

    /// Copia para `to` o arquivo que a variável `var` do ambiente do agente aponta, como ele está
    /// agora.
    pub fn copy_env_file(self, var: &str, to: &std::path::Path) -> Self {
        self.step(json!({"copy_env_file": {"var": var, "to": to}}))
    }

    /// O processo morre com este código.
    pub fn exit(self, code: u8) -> Self {
        self.step(json!({"exit": code}))
    }

    /// Chama a tool `tool` do servidor MCP stdio `server` da sessão, que o agente sobe na
    /// primeira chamada, e grava em `record` o `tools/list` (`tools`) e a resposta do
    /// `tools/call` (`result`). Com `flag_hooks`, roda antes os hooks `PreToolUse` amplos da camada
    /// de flag, como o Claude Code; com `session`, manda o texto do resultado ao cliente numa tool
    /// call concluída.
    pub fn call_mcp_tool(
        self,
        server: &str,
        tool: &str,
        arguments: Value,
        record: &std::path::Path,
        flag_hooks: bool,
        session: Option<&str>,
    ) -> Self {
        self.step(json!({"call_mcp_tool": {
            "server": server, "tool": tool, "arguments": arguments, "record": record,
            "flag_hooks": flag_hooks, "session": session,
        }}))
    }

    /// Segue `then` se o processo subiu com o argumento `arg`, senão `otherwise`.
    pub fn if_arg(self, arg: &str, then: Self, otherwise: Self) -> Self {
        self.step(json!({"if_arg": {"arg": arg, "then": then.steps, "otherwise": otherwise.steps}}))
    }

    fn step(mut self, step: Value) -> Self {
        self.steps.push(step);
        self
    }
}

/// A config option de modelo do Claude Agent, com `current` escolhido entre `default` e `opus`.
pub fn model_option(current: &str) -> Value {
    json!({
        "configId": "model", "name": "Modelo", "category": "model",
        "type": "select", "currentValue": current,
        "options": [
            {"value": "default", "name": "Padrão"},
            {"value": "opus", "name": "Opus"},
        ],
    })
}

/// O agente falso com um roteiro por processo que sobe.
pub struct FakeAgent {
    dir: TempDir,
}

impl FakeAgent {
    pub fn new(launches: impl IntoIterator<Item = Script>) -> Self {
        let fake = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fake.script(launches);
        super::xprotect::known_executable(
            &fake.executable(),
            &super::xprotect::fake_agent_launcher(&binary()),
        );
        fake
    }

    /// Troca os roteiros dos processos que ainda vão subir.
    pub fn script(&self, launches: impl IntoIterator<Item = Script>) {
        let launches: Vec<Vec<Value>> = launches.into_iter().map(|script| script.steps).collect();
        fs::write(
            self.dir.path().join("script.json"),
            serde_json::to_vec(&launches).unwrap(),
        )
        .unwrap();
    }

    /// O executável que sobe o agente, para o `TRAMA_CLAUDE_ACP_EXECUTABLE`.
    pub fn executable(&self) -> PathBuf {
        self.dir.path().join("claude-agent-acp")
    }

    /// Quantos processos do agente subiram até agora.
    pub fn launched(&self) -> usize {
        let mut launched = 0;
        while self
            .dir
            .path()
            .join(format!("launch-{launched}.json"))
            .exists()
        {
            launched += 1;
        }
        launched
    }

    /// O ambiente com que o processo `n` subiu.
    pub fn environment(&self, n: usize) -> Value {
        let path = self.dir.path().join(format!("launch-{n}.json"));
        let launch: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        launch["env"].clone()
    }

    /// Espera o processo `n` do agente acabar e o runtime recolhê-lo.
    pub async fn gone(&self, n: usize) {
        let pid = self.environment_of(n)["pid"].to_string();
        tokio::time::timeout(super::PATIENCE, async {
            while std::process::Command::new("kill")
                .args(["-0", &pid])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
            {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("o processo do agente continuou vivo");
    }

    /// Como o processo `n` subiu: o pid, o grupo, os argumentos e o ambiente.
    pub fn launch(&self, n: usize) -> Value {
        self.environment_of(n)
    }

    fn environment_of(&self, n: usize) -> Value {
        let path = self.dir.path().join(format!("launch-{n}.json"));
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    /// Todas as mensagens que os processos receberam até agora, em ordem.
    pub fn received(&self) -> Vec<Value> {
        (0..self.launched())
            .flat_map(|n| {
                let path = self.dir.path().join(format!("received-{n}.jsonl"));
                let text = fs::read_to_string(path).unwrap_or_default();
                text.split_inclusive('\n')
                    .filter(|line| line.ends_with('\n'))
                    .map(|line| serde_json::from_str::<Value>(line).unwrap())
                    .collect::<Vec<_>>()
            })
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

    /// Espera o agente receber este método, sem pressupor quanto o runtime leva para enviá-lo.
    pub async fn wait_for(&self, method: &str) {
        tokio::time::timeout(super::PATIENCE, async {
            while self.params(method).is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("o agente não recebeu o método esperado");
    }

    /// As respostas que o cliente deu ao pedido `id`, em ordem.
    pub fn answers(&self, id: &Value) -> Vec<Value> {
        self.received()
            .into_iter()
            .filter(|message| message.get("method").is_none() && message["id"] == *id)
            .map(|message| message["result"].clone())
            .collect()
    }
}

impl Env {
    /// Como [`Env::new`], com o Claude Agent no agente falso e um ambiente fixo para ele, no lugar
    /// do login shell de quem roda os testes.
    pub async fn with_agent(server: &TestServer, fake: &FakeAgent) -> Self {
        Self::with_agent_at(server, Some(fake.executable())).await
    }

    /// Como [`Env::with_agent`], com as opções ajustadas por `adjust`.
    pub async fn with_agent_and(
        server: &TestServer,
        fake: &FakeAgent,
        adjust: impl FnOnce(Options) -> Options,
    ) -> Self {
        let lookup = lookup(server, Some(fake.executable()));
        Self::with(server, move |options: Options| {
            adjust(claude_agent_on(options.with_env(lookup)))
        })
        .await
    }

    /// Como [`Env::with_agent`], sem ligar o Claude Agent: só o arquivo de settings o liga.
    pub async fn with_agent_switch_in_files(server: &TestServer, fake: &FakeAgent) -> Self {
        let lookup = lookup(server, Some(fake.executable()));
        Self::with(server, move |options: Options| options.with_env(lookup)).await
    }

    /// Como [`Env::with_agent`], com `TRAMA_CLAUDE_ACP_EXECUTABLE` em `executable`, ou sem ela.
    pub async fn with_agent_at(server: &TestServer, executable: Option<PathBuf>) -> Self {
        let lookup = lookup(server, executable);
        Self::with(server, move |options: Options| {
            claude_agent_on(options.with_env(lookup))
        })
        .await
    }

    /// Outro runtime na mesma instância, como o de outro processo, com o mesmo agente falso.
    pub async fn reopen_with_agent(&self, server: &TestServer, fake: &FakeAgent) -> Runtime {
        let options = claude_agent_on(Options::default())
            .with_local_model_servers(false)
            .with_home(self.home())
            .with_system_root(self.system())
            .with_key_source(self.keys.clone())
            .with_env(lookup(server, Some(fake.executable())))
            .with_agent_environment([
                ("PATH", std::ffi::OsString::from("/usr/bin:/bin")),
                ("HOME", self.home().into_os_string()),
            ]);
        Runtime::open_with(Instance::at(self.instance()), options)
            .await
            .unwrap()
    }
}

/// The options with the Claude Agent's switch on (L143, L176): it starts off, and an agent that is
/// off refuses the turn.
pub fn claude_agent_on(options: Options) -> Options {
    options.with_setting("agents.claude-agent.enabled", serde_json::json!(true))
}

/// As variáveis de ambiente do runtime: a Anthropic no servidor local e o executável do Claude
/// Agent, se há um.
fn lookup(
    server: &TestServer,
    executable: Option<PathBuf>,
) -> impl Fn(&str) -> Option<String> + Send + Sync + 'static {
    let base_url = server.base_url();
    let executable = executable.map(|path| path.display().to_string());
    move |name| match name {
        "ANTHROPIC_API_KEY" => Some(KEY.to_owned()),
        "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
        "TRAMA_CLAUDE_ACP_EXECUTABLE" => executable.clone(),
        _ => None,
    }
}
