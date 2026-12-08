//! O ambiente comum dos testes do binário `trama`: uma pasta home e uma instância temporárias, um
//! diretório de trabalho, o servidor local roteirizado e os emissores dos logins dos testes do
//! `trama-llm`, no lugar da Anthropic e dos emissores reais, e o agente ACP falso do `trama-acp`.
//!
//! O processo do `trama` recebe só as variáveis que o teste dá, mais o `PATH` e as da medição de
//! cobertura: nada do ambiente de quem roda os testes chega a ele, nem uma chave de verdade.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code, unused_imports)]

pub mod agent;
#[path = "../../../trama-llm/tests/common/anthropic.rs"]
pub mod anthropic;
pub mod app;
#[path = "../../../trama-llm/tests/common/copilot.rs"]
pub mod copilot;
#[path = "../../../trama-runtime/tests/common/delta.rs"]
pub mod delta;
#[path = "../../../trama-environments/tests/common/fakes.rs"]
pub mod fakes;
#[path = "../../../trama-llm/tests/common/keys.rs"]
pub mod keys;
#[path = "../../../trama-llm/tests/common/login.rs"]
pub mod login;
pub mod pty;
#[path = "../../../trama-llm/tests/common/server.rs"]
pub mod server;
#[path = "../../../trama-llm/tests/common/websocket.rs"]
pub mod websocket;
#[path = "../../../trama-acp/tests/common/xprotect.rs"]
pub mod xprotect;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use trama_core::{
    ContentBlock, Message, MessageId, Role, SystemClock, ThreadId, Timestamp, TurnId,
};
use trama_db::Db;

pub use keys::MemoryKey;
pub use server::{Ending, Piece, Recorded, Reply, TestServer};

/// Quanto um teste espera o processo antes de desistir. Folgado para a máquina carregada: o prazo
/// só declara a falha.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// A chave que o ambiente do processo dá à Anthropic.
pub const KEY: &str = "chave-de-teste";

/// Uma mensagem do transcript com um bloco de texto, para os roteiros da Messages API.
pub fn message(role: Role, text: &str) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: ThreadId::new(),
        turn_id: TurnId::new(),
        seq: 0,
        role,
        content: vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
        created_at: Timestamp::from_millis(0),
    }
}

/// Uma linha de evento SSE: `event:` com o nome e `data:` com o JSON, terminada em linha vazia.
pub fn sse(name: &str, data: Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

/// Um bloco `tool_use` inteiro da Messages API: o início, o input num `input_json_delta` e o fim.
pub fn tool_use_block(index: usize, id: &str, name: &str, input: &Value) -> String {
    anthropic::block_start(
        index,
        serde_json::json!({ "type": "tool_use", "id": id, "name": name, "input": {} }),
    ) + &anthropic::delta(
        index,
        serde_json::json!({ "type": "input_json_delta", "partial_json": input.to_string() }),
    ) + &anthropic::block_stop(index)
}

/// O modelo padrão no catálogo que o servidor da Anthropic lista: 32 mil tokens de saída e sem
/// thinking.
pub fn default_catalog() -> Reply {
    anthropic::listing(vec![anthropic::listed("claude-opus-5-5", 32_000)])
}

/// As pastas de um teste: a home, a instância e o diretório `projeto`, de onde o `trama` roda.
pub struct Cli {
    pub dir: TempDir,
}

impl Cli {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        fs::create_dir(dir.path().join("projeto")).unwrap();
        Self { dir }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// O diretório que `TRAMA_HOME` aponta.
    pub fn instance(&self) -> PathBuf {
        self.dir.path().join("instancia")
    }

    /// Liga o Claude Agent no arquivo de settings da instância, sem mexer no resto dele: ele
    /// começa desligado, e um agente desligado recusa o turno (L176).
    pub fn claude_agent_on(&self) {
        fs::create_dir_all(self.instance()).unwrap();
        let file = self.instance().join("settings.json");
        let mut settings: Value = fs::read(&file).map_or_else(
            |_| json!({}),
            |bytes| serde_json::from_slice(&bytes).unwrap(),
        );
        settings["agents"]["claude-agent"]["enabled"] = json!(true);
        fs::write(file, settings.to_string()).unwrap();
    }

    pub fn project(&self) -> PathBuf {
        self.dir.path().join("projeto")
    }

    /// O arquivo JSON de onde o `trama` lê as amostras da máquina falsa.
    pub fn machine_sample(&self) -> PathBuf {
        self.dir.path().join("maquina.json")
    }

    /// O `trama` no projeto, com `TRAMA_HOME` na instância e a Anthropic no servidor local, que
    /// lista o [`default_catalog`].
    pub fn trama(&self, server: &TestServer) -> Command {
        server.always("GET", "/v1/models", default_catalog());
        let mut command = self.bare();
        command
            .env("TRAMA_HOME", self.instance())
            .env("ANTHROPIC_API_KEY", KEY)
            .env("ANTHROPIC_BASE_URL", server.base_url());
        command
    }

    /// O `trama` no projeto, com home temporária e o agente desativado até o teste apontar o falso.
    pub fn bare(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_trama"));
        command
            .env_clear()
            .envs(std::env::vars().filter(|(name, _)| inherited(name)))
            .env("HOME", self.home())
            // Nenhum teste lê a máquina real: sem o arquivo, o monitor não mede nada.
            .env("TRAMA_MACHINE_SAMPLE_FILE", self.machine_sample())
            .env(
                "TRAMA_CLAUDE_ACP_EXECUTABLE",
                self.dir.path().join("agent-not-configured"),
            )
            .current_dir(self.project())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    /// O banco da instância, como outro processo o abriria.
    pub fn db(&self) -> Db {
        Db::open(&self.instance().join("trama.db"), SystemClock).unwrap()
    }
}

/// As variáveis do ambiente de quem roda os testes que chegam ao processo: o `PATH` e as que a
/// medição de cobertura usa para gravar os perfis do binário.
fn inherited(name: &str) -> bool {
    name == "PATH" || name.starts_with("LLVM_") || name.starts_with("CARGO_LLVM_COV")
}

/// Roda o comando até o fim, sem esperar além da paciência.
pub async fn output(command: &mut Command) -> Output {
    tokio::time::timeout(PATIENCE, command.output())
        .await
        .expect("o trama não terminou a tempo")
        .unwrap()
}

/// Roda o comando com `input` no stdin até o fim.
pub async fn output_with_stdin(command: &mut Command, input: &str) -> Output {
    let mut child = command.stdin(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).await.unwrap();
    drop(stdin);
    tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .expect("o trama não terminou a tempo")
        .unwrap()
}

/// O começo do bloco `<checkout-path>` (K40), que vai no primeiro turno de toda thread.
pub const CHECKOUT_PATH: &str = "<checkout-path>";

/// O corpo do request sem a mensagem do bloco `<checkout-path>`, para os testes que olham outra
/// coisa na ordem das mensagens.
pub fn without_checkout_path(body: &Value) -> Value {
    let mut body = body.clone();
    if let Some(messages) = body["messages"].as_array() {
        let kept: Vec<Value> = messages
            .iter()
            .filter(|message| {
                let text = match &message["content"] {
                    Value::String(text) => Some(text.as_str()),
                    Value::Array(items) if items.len() == 1 => items[0]["text"].as_str(),
                    _ => None,
                };
                !text.is_some_and(|text| text.starts_with(CHECKOUT_PATH))
            })
            .cloned()
            .collect();
        body["messages"] = Value::Array(kept);
    }
    body
}

/// As mensagens do transcript sem a do bloco `<checkout-path>` (K40).
pub fn conversation(messages: &[Message]) -> Vec<&Message> {
    messages
        .iter()
        .filter(|message| {
            !matches!(
                message.content.as_slice(),
                [trama_core::ContentBlock::Text { text }] if text.starts_with(CHECKOUT_PATH)
            )
        })
        .collect()
}

/// O texto de um prompt ACP sem o bloco `<checkout-path>` que a abertura do primeiro turno junta.
pub fn without_path_block(text: &str) -> String {
    let Some(start) = text.find(CHECKOUT_PATH) else {
        return text.to_owned();
    };
    let end = text[start..]
        .find("</checkout-path>")
        .map_or(text.len(), |end| start + end + "</checkout-path>".len());
    let before = text[..start].trim_end_matches('\n');
    let after = text[end..].trim_start_matches('\n');
    match (before.is_empty(), after.is_empty()) {
        (true, _) => after.to_owned(),
        (false, true) => before.to_owned(),
        (false, false) => format!("{before}\n\n{after}"),
    }
}

/// O prompt ACP (a lista de blocos, ou um valor com `prompt`) sem o bloco `<checkout-path>` que a
/// abertura do primeiro turno junta ao texto.
pub fn without_path_prompt(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(without_path_prompt).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| {
                    let item = match (key.as_str(), item) {
                        ("text", Value::String(text)) => Value::String(without_path_block(text)),
                        _ => without_path_prompt(item),
                    };
                    (key.clone(), item)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// O marcador do checkout num diretório.
pub fn marker(dir: &Path) -> PathBuf {
    dir.join(".trama").join("checkout.local.json")
}

/// Lê o pipe do processo até ele mostrar `expected`, sem esperar além da paciência, e devolve o
/// que leu.
pub async fn read_until(pipe: &mut (impl AsyncRead + Unpin), expected: &str) -> String {
    let mut shown = Vec::new();
    tokio::time::timeout(PATIENCE, async {
        let mut piece = [0; 1024];
        while !String::from_utf8_lossy(&shown).contains(expected) {
            let read = pipe.read(&mut piece).await.unwrap();
            assert!(read > 0, "o pipe fechou sem mostrar {expected:?}");
            shown.extend_from_slice(&piece[..read]);
        }
    })
    .await
    .expect("o trama não mostrou o esperado a tempo");
    String::from_utf8(shown).unwrap()
}

/// Manda ao processo um SIGINT, o Ctrl-C do terminal.
pub fn interrupt(child: &Child) {
    let pid = child.id().expect("o processo já terminou");
    let sent = std::process::Command::new("kill")
        .args(["-INT", &pid.to_string()])
        .status()
        .unwrap();
    assert!(sent.success(), "kill -INT falhou");
}

impl Cli {
    /// O arquivo com a chave de cifra das credenciais, no lugar do keychain.
    pub fn key_file(&self) -> PathBuf {
        self.dir.path().join("chave")
    }

    /// O `trama` no projeto, com `TRAMA_HOME` na instância, a chave de cifra num arquivo e
    /// nenhuma chave de provider no ambiente.
    pub fn auth(&self) -> Command {
        let mut command = self.bare();
        command
            .env("TRAMA_HOME", self.instance())
            .env("TRAMA_CREDENTIALS_KEY_FILE", self.key_file());
        command
    }
}

/// O agente ACP falso do `trama-acp`, que o `cargo test --workspace` compila ao lado do `trama`.
fn fake_agent_binary() -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_trama")).with_file_name("trama-acp-fake-agent");
    assert!(
        path.is_file(),
        "o agente falso não está em {}: rode os testes com --workspace",
        path.display()
    );
    path
}

/// O agente ACP falso com um roteiro por processo que sobe, e o executável que o sobe, para o
/// `TRAMA_CLAUDE_ACP_EXECUTABLE`.
pub struct FakeAgent {
    dir: TempDir,
}

impl FakeAgent {
    /// O agente com estes roteiros: o primeiro processo segue o primeiro, e assim por diante.
    pub fn new(launches: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("script.json"), launches.to_string()).unwrap();
        let launcher = xprotect::fake_agent_launcher(&fake_agent_binary());
        xprotect::known_executable(&dir.path().join("claude-agent-acp"), &launcher);
        Self { dir }
    }

    /// O executável que sobe o agente.
    pub fn executable(&self) -> PathBuf {
        self.dir.path().join("claude-agent-acp")
    }

    /// Como o processo `n` subiu: o pid, o grupo, os argumentos e o ambiente.
    pub fn launch(&self, n: usize) -> Value {
        let text = fs::read_to_string(self.dir.path().join(format!("launch-{n}.json"))).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    /// Os métodos que o processo `n` recebeu, em ordem.
    pub fn methods(&self, n: usize) -> Vec<String> {
        let text = fs::read_to_string(self.dir.path().join(format!("received-{n}.jsonl"))).unwrap();
        text.lines()
            .filter_map(|line| {
                let message: Value = serde_json::from_str(line).ok()?;
                message["method"].as_str().map(str::to_owned)
            })
            .collect()
    }
}

/// O `initialize` de um Claude Agent com `auth/status` e o login por terminal.
pub fn agent_handshake() -> Value {
    json!([
        { "expect": "initialize" },
        { "reply": {
            "protocolVersion": 2,
            "info": { "name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0" },
            "capabilities": { "session": {}, "auth": { "status": {} } },
            "authMethods": [{
                "type": "terminal",
                "methodId": "claude-login",
                "name": "Entrar com a conta Claude",
                "args": ["--cli"],
                "env": [{ "name": "CLAUDE_LOGIN", "value": "1" }],
            }],
        } },
    ])
}
