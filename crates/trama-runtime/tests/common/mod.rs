//! O ambiente comum dos testes do runtime: uma instância temporária, um diretório de trabalho e
//! o servidor local roteirizado dos testes do `trama-llm`, no lugar da Anthropic.
//!
//! O servidor e os roteiros dos providers são os mesmos arquivos do `trama-llm`, incluídos pelo
//! caminho: um só servidor falso de provider para os dois crates. A chave das credenciais fica na
//! memória do teste, nunca no keychain.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code, unused_imports)]

pub mod agent;
#[path = "../../../trama-llm/tests/common/anthropic.rs"]
pub mod anthropic;
#[path = "../../../trama-llm/tests/common/chat.rs"]
pub mod chat;
#[path = "../../../trama-llm/tests/common/copilot.rs"]
pub mod copilot;
pub mod delta;
#[path = "../../../trama-environments/tests/common/fakes.rs"]
pub mod fakes;
#[path = "../../../trama-llm/tests/common/gemini.rs"]
pub mod gemini;
#[path = "../../../trama-llm/tests/common/keys.rs"]
pub mod keys;
#[path = "../../../trama-llm/tests/common/login.rs"]
pub mod login;
#[path = "../../../trama-llm/tests/common/openai.rs"]
pub mod openai;
#[path = "../../../trama-llm/tests/common/opencode.rs"]
pub mod opencode;
#[path = "../../../trama-llm/tests/common/server.rs"]
pub mod server;
#[path = "../../../trama-llm/tests/common/websocket.rs"]
pub mod websocket;
#[path = "../../../trama-acp/tests/common/xprotect.rs"]
pub mod xprotect;

pub mod fifo;
pub mod machine;
pub mod mcp;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;
use trama_core::{
    ContentBlock, FixedClock, Message, MessageId, Role, SystemClock, ThreadId, Timestamp, TurnId,
};
use trama_db::{Db, Transcript};
use trama_runtime::{Instance, Options, Prompt, Runtime, TurnEvent, TurnHandle, TurnOutcome};

pub use keys::MemoryKey;
pub use server::{Ending, Piece, Recorded, Reply, TestServer};
pub use websocket::{Heard, WsReply};

/// Quanto um teste espera por um evento ou por uma gravação antes de desistir. Folgado para a
/// máquina carregada: o prazo só declara a falha.
pub const PATIENCE: Duration = Duration::from_secs(60);

pub const START: Timestamp = Timestamp::from_millis(1_763_312_400_000);

/// A chave que o ambiente da instância de teste dá à Anthropic.
pub const KEY: &str = "chave-de-teste";

/// Uma mensagem do transcript com um bloco de texto, para os roteiros da Messages API.
pub fn message(role: Role, text: &str) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: ThreadId::new(),
        turn_id: TurnId::new(),
        seq: 0,
        role,
        content: text_blocks(text),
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

/// O começo do bloco `<checkout-path>` (K40), que vai no primeiro turno de toda thread.
pub const CHECKOUT_PATH: &str = "<checkout-path>";

/// Se a mensagem do request é só o bloco `<checkout-path>`.
pub fn is_checkout_path(message: &Value) -> bool {
    let text = match &message["content"] {
        Value::String(text) => Some(text.as_str()),
        Value::Array(items) if items.len() == 1 => items[0]["text"].as_str(),
        _ => None,
    };
    text.is_some_and(|text| text.starts_with(CHECKOUT_PATH))
}

/// As mensagens do request sem a do bloco `<checkout-path>`, para os testes que olham outra coisa
/// na ordem das mensagens.
pub fn messages(body: &Value) -> Vec<Value> {
    body["messages"]
        .as_array()
        .expect("o corpo do request tem as mensagens")
        .iter()
        .filter(|message| !is_checkout_path(message))
        .cloned()
        .collect()
}

/// O corpo do request sem a mensagem do bloco `<checkout-path>`, nas `messages` da Messages e da
/// Chat Completions e no `input` da Responses.
pub fn without_checkout_path(body: &Value) -> Value {
    let mut body = body.clone();
    if body["messages"].is_array() {
        body["messages"] = Value::Array(messages(&body));
    }
    if let Some(input) = body["input"].as_array() {
        let kept = input
            .iter()
            .filter(|item| !is_checkout_path(item))
            .cloned()
            .collect();
        body["input"] = Value::Array(kept);
    }
    body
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

/// As mensagens do transcript sem a do bloco `<checkout-path>` (K40).
pub fn conversation(messages: &[trama_core::Message]) -> Vec<&trama_core::Message> {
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

/// As mensagens do request sem os marcadores de cache, que andam entre os requests.
pub fn without_cache(body: &Value) -> Vec<Value> {
    fn strip(value: &Value) -> Value {
        match value {
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .filter(|(key, _)| *key != "cache_control")
                    .map(|(key, value)| (key.clone(), strip(value)))
                    .collect(),
            ),
            Value::Array(items) => Value::Array(items.iter().map(strip).collect()),
            other => other.clone(),
        }
    }
    body["messages"]
        .as_array()
        .expect("o corpo do request tem as mensagens")
        .iter()
        .map(strip)
        .collect()
}

/// O texto do `system` de um corpo da Messages API, em texto ou em blocos, como com o cache do
/// prompt.
pub fn system_text(body: &Value) -> Option<String> {
    match &body["system"] {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => Some(
            blocks
                .iter()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n\n"),
        ),
        _ => None,
    }
}

pub fn text_blocks(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: text.to_owned(),
    }]
}

/// O modelo padrão no catálogo que o servidor da Anthropic lista: 32 mil tokens de saída e sem
/// thinking.
pub fn default_catalog() -> Reply {
    anthropic::listing(vec![anthropic::listed("claude-opus-5-5", 32_000)])
}

/// Uma instância num diretório temporário, com o relógio parado em [`START`], a Anthropic no
/// servidor local, que lista o [`default_catalog`], e uma pasta home vazia, e um diretório
/// `projeto` ainda sem workspace.
///
/// A pasta home é temporária para os turnos nunca lerem as instruções pessoais de quem roda os
/// testes, e a chave das credenciais fica na memória do teste.
pub struct Env {
    pub dir: TempDir,
    pub clock: Arc<FixedClock>,
    pub keys: MemoryKey,
    pub runtime: Runtime,
}

impl Env {
    pub async fn new(server: &TestServer) -> Self {
        Self::with(server, |options| options).await
    }

    /// Como [`Env::new`], com as opções ajustadas por `adjust`.
    pub async fn with(server: &TestServer, adjust: impl FnOnce(Options) -> Options) -> Self {
        server.always("GET", "/v1/models", default_catalog());
        Self::fixture(|dir, clock, keys| adjust(options(server, dir, clock, keys))).await
    }

    pub async fn without_provider(adjust: impl FnOnce(Options) -> Options) -> Self {
        Self::fixture(|dir, clock, keys| {
            adjust(isolated_options(dir, clock, keys).with_env(|_| None))
        })
        .await
    }

    async fn fixture(options: impl FnOnce(&Path, &Arc<FixedClock>, &MemoryKey) -> Options) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("projeto")).unwrap();
        fs::create_dir(dir.path().join("home")).unwrap();
        let clock = Arc::new(FixedClock::at(START));
        let keys = MemoryKey::empty();
        let options = options(dir.path(), &clock, &keys);
        let instance = Instance::at(dir.path().join("instancia"));
        let runtime = Runtime::open_with(instance, options).await.unwrap();
        Self {
            dir,
            clock,
            keys,
            runtime,
        }
    }

    /// Outro runtime na mesma instância, como o de outro processo: o mesmo relógio, a mesma
    /// pasta home e a mesma Anthropic, com o seu próprio dono de reserva e as opções ajustadas
    /// por `adjust`.
    pub async fn other_runtime(
        &self,
        server: &TestServer,
        adjust: impl FnOnce(Options) -> Options,
    ) -> Runtime {
        let options = options(server, self.dir.path(), &self.clock, &self.keys);
        let instance = Instance::at(self.instance());
        Runtime::open_with(instance, adjust(options)).await.unwrap()
    }

    pub fn project(&self) -> PathBuf {
        self.dir.path().join("projeto")
    }

    /// A raiz do sistema de onde o runtime confere os arquivos de administrador do Claude Code.
    pub fn system(&self) -> PathBuf {
        self.dir.path().join("sistema")
    }

    /// A pasta home que o runtime enxerga.
    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// O diretório da instância.
    pub fn instance(&self) -> PathBuf {
        self.runtime.instance().dir().to_path_buf()
    }

    /// Abre o projeto como workspace e começa nele uma thread com o prompt.
    pub async fn start(&self, prompt: &str) -> TurnHandle {
        let opened = self.runtime.open_workspace(self.project()).await.unwrap();
        self.runtime
            .start_thread(opened.opened.checkout.id, Prompt::text(prompt))
            .await
            .unwrap()
    }

    /// Outra conexão ao banco da instância, como a de outro processo.
    pub fn other_connection(&self) -> Db {
        Db::open(&self.runtime.instance().database(), SystemClock).unwrap()
    }
}

/// As opções dos runtimes de teste: o relógio, a pasta home e a chave do teste, e a Anthropic no
/// servidor local.
fn options(server: &TestServer, dir: &Path, clock: &Arc<FixedClock>, keys: &MemoryKey) -> Options {
    let base_url = server.base_url();
    isolated_options(dir, clock, keys).with_env(without_agent(move |name| match name {
        "ANTHROPIC_API_KEY" => Some(KEY.to_owned()),
        "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
        _ => None,
    }))
}

fn isolated_options(dir: &Path, clock: &Arc<FixedClock>, keys: &MemoryKey) -> Options {
    Options::default()
        .with_clock(Arc::clone(clock))
        .with_home(dir.join("home"))
        .with_system_root(dir.join("sistema"))
        .with_key_source(keys.clone())
        // Nenhum teste lê a máquina real: sem amostra escolhida, o monitor não mede nada.
        .with_machine_sampler(machine::FakeMachine::default())
        // Nor the machine's own Ollama or LM Studio (#213).
        .with_local_model_servers(false)
        .with_agent_environment([
            ("PATH", std::ffi::OsString::from("/usr/bin:/bin")),
            ("HOME", dir.join("home").into_os_string()),
        ])
}

/// O próximo evento do turno, sem esperar além da paciência.
pub async fn next(handle: &mut TurnHandle) -> Option<TurnEvent> {
    tokio::time::timeout(PATIENCE, handle.next_event())
        .await
        .expect("o turno não mandou evento a tempo")
}

/// Asks `check` again, a moment apart, until it gives a value, and returns the value; after the
/// patience, the test fails with `what`. The patience is only the bound to call a failure.
pub async fn wait_until<T>(what: &str, mut check: impl AsyncFnMut() -> Option<T>) -> T {
    tokio::time::timeout(PATIENCE, async {
        loop {
            if let Some(found) = check().await {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} did not happen in time"))
}

/// Reads the instance events of the subscriber until one matches, and returns it.
pub async fn heard(
    events: &mut tokio::sync::broadcast::Receiver<trama_runtime::InstanceEvent>,
    matches: impl Fn(&trama_runtime::InstanceEvent) -> bool + Send + Sync,
) -> trama_runtime::InstanceEvent {
    tokio::time::timeout(PATIENCE, async {
        loop {
            let event = events.recv().await.expect("the channel stays open");
            if matches(&event) {
                return event;
            }
        }
    })
    .await
    .expect("the expected event did not come in time")
}

/// Lê os eventos do turno até o fim e devolve os eventos e o desfecho.
pub async fn finish(mut handle: TurnHandle) -> (Vec<TurnEvent>, TurnOutcome) {
    tokio::time::timeout(PATIENCE, async move {
        let mut events = Vec::new();
        while let Some(event) = handle.next_event().await {
            events.push(event);
        }
        (events, handle.outcome().await.unwrap())
    })
    .await
    .expect("o turno não terminou a tempo")
}

/// Lê o transcript por `db` até `done` aceitá-lo, ou desiste depois da paciência. Bloqueia quem
/// chama: o turno anda nas outras threads do runtime de teste.
pub fn eventually(db: &Db, thread: ThreadId, done: impl Fn(&Transcript) -> bool) -> Transcript {
    let started = Instant::now();
    loop {
        let transcript = db.load_transcript(thread).unwrap();
        if done(&transcript) {
            return transcript;
        }
        assert!(
            started.elapsed() < PATIENCE,
            "o banco não chegou ao estado esperado: {transcript:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Os blocos da resposta do assistente no último turno, se ela já foi gravada.
pub fn reply(transcript: &Transcript) -> Option<&[ContentBlock]> {
    let record = transcript.turns.last()?;
    record
        .messages
        .iter()
        .rev()
        .find(|message| message.role == Role::Assistant)
        .map(|message| message.content.as_slice())
}

/// Os pedaços de texto dos eventos, juntos.
pub fn streamed_text(events: &[TurnEvent]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// O caminho do marcador do checkout num diretório.
pub fn marker(dir: &Path) -> PathBuf {
    dir.join(".trama").join("checkout.local.json")
}

/// Um teste sem agente configurado falha localmente se tentar usá-lo; nunca instala pela rede.
pub fn without_agent(
    lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
) -> impl Fn(&str) -> Option<String> + Send + Sync + 'static {
    let dir = tempfile::tempdir().unwrap();
    move |name| {
        let value = lookup(name);
        if name == "TRAMA_CLAUDE_ACP_EXECUTABLE" && value.as_ref().is_none_or(String::is_empty) {
            Some(
                dir.path()
                    .join("agent-not-configured")
                    .display()
                    .to_string(),
            )
        } else {
            value
        }
    }
}
