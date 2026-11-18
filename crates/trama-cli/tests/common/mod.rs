//! O ambiente comum dos testes do binário `trama`: uma pasta home e uma instância temporárias, um
//! diretório de trabalho e o servidor local roteirizado dos testes do `trama-llm`, no lugar da
//! Anthropic.
//!
//! O processo do `trama` recebe só as variáveis que o teste dá, mais o `PATH` e as da medição de
//! cobertura: nada do ambiente de quem roda os testes chega a ele, nem uma chave de verdade.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code, unused_imports)]

#[path = "../../../trama-llm/tests/common/anthropic.rs"]
pub mod anthropic;
#[path = "../../../trama-llm/tests/common/server.rs"]
pub mod server;
#[path = "../../../trama-llm/tests/common/websocket.rs"]
pub mod websocket;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use trama_core::{
    ContentBlock, Message, MessageId, Role, SystemClock, ThreadId, Timestamp, TurnId,
};
use trama_db::Db;

pub use server::{Ending, Piece, Recorded, Reply, TestServer};

/// Quanto um teste espera o processo antes de desistir.
pub const PATIENCE: Duration = Duration::from_secs(30);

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

    pub fn project(&self) -> PathBuf {
        self.dir.path().join("projeto")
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

    /// O `trama` no projeto só com a home, o `PATH` e as variáveis da cobertura.
    pub fn bare(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_trama"));
        command
            .env_clear()
            .envs(std::env::vars().filter(|(name, _)| inherited(name)))
            .env("HOME", self.home())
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
