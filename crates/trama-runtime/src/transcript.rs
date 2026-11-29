//! O JSONL do `transcript_path` (I20 e I53 (5) do grill do M4b).
//!
//! Cada thread mantém `<instância>/transcripts/<thread>.jsonl` no formato observado do Claude
//! Code: uma linha por mensagem, com `type`, `message`, `uuid`, `parentUuid`, `sessionId`,
//! `timestamp` e `cwd`. O processo que executa a thread acrescenta ao arquivo as mensagens que ele
//! ainda não tem nos pontos em que o turno não muda mais nenhuma delas: no começo de cada rodada,
//! antes do `Stop` e do `PostToolBatch` e depois que o turno fecha. Entre esses pontos, como no
//! Claude Code, o arquivo pode estar atrasado. Uma mensagem já escrita não é escrita de novo, nem
//! por outro processo: o primeiro acréscimo de cada thread no processo lê os `uuid` do arquivo.
//!
//! O conteúdo já vem do banco sem os valores do cofre com a redação ligada. Os avisos de hook
//! ficam de fora, o conteúdo externo de um agente vira texto, e as tools aparecem com os nomes do
//! Claude Code, como nos hooks (I04).

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tokio::sync::Mutex;
use trama_core::external::as_text;
use trama_core::{ContentBlock, Message, Reasoning, Role, ThreadId, Timestamp, Turn};
use trama_extensions::tool_names;

use crate::RuntimeError;
use crate::runtime::Inner;

/// As mensagens de cada thread que este processo já sabe escritas no JSONL dela.
#[derive(Debug, Default)]
pub struct Transcripts {
    threads: Mutex<HashMap<ThreadId, Written>>,
}

impl Transcripts {
    /// Esquece o que sabe dos JSONL das threads apagadas.
    pub async fn forget(&self, threads: &[ThreadId]) {
        self.threads
            .lock()
            .await
            .retain(|thread, _| !threads.contains(thread));
    }
}

/// O que o JSONL de uma thread já tem: os `uuid` das mensagens e o da última linha, o
/// `parentUuid` da seguinte.
#[derive(Debug, Default)]
struct Written {
    uuids: HashSet<String>,
    last: Option<String>,
}

impl Written {
    /// O que o arquivo já tem; nada quando ele não existe. Uma linha que não se lê não conta.
    fn read(file: &Path) -> Self {
        let mut written = Self::default();
        let Ok(text) = fs::read_to_string(file) else {
            return written;
        };
        for line in text.lines() {
            let uuid = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|line| line["uuid"].as_str().map(str::to_owned));
            if let Some(uuid) = uuid {
                written.uuids.insert(uuid.clone());
                written.last = Some(uuid);
            }
        }
        written
    }
}

/// Por que o JSONL não foi atualizado.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("{}: {source}", file.display())]
    Io { file: PathBuf, source: io::Error },
}

/// Acrescenta ao JSONL da thread as mensagens que ele ainda não tem. Uma falha não para o turno:
/// o arquivo fica como estava, e o próximo acréscimo tenta de novo.
pub async fn sync(inner: &Inner, thread: ThreadId) {
    if let Err(error) = append(inner, thread).await {
        tracing::warn!(%error, %thread, "the thread transcript file could not be updated");
    }
}

async fn append(inner: &Inner, thread: ThreadId) -> Result<(), Failure> {
    let (transcript, cwd) = inner
        .db
        .run(move |db| Ok((db.load_transcript(thread)?, db.thread_scope(thread)?.root)))
        .await?;
    let file = inner.instance.transcript(thread);
    let mut threads = inner.transcripts.threads.lock().await;
    let written = threads
        .entry(thread)
        .or_insert_with(|| Written::read(&file));
    let mut text = String::new();
    let mut last = written.last.clone();
    let mut added = Vec::new();
    for record in &transcript.turns {
        for message in &record.messages {
            let uuid = message.id.to_string();
            if written.uuids.contains(&uuid) {
                continue;
            }
            if let Some(line) = line(message, &record.turn, &cwd, last.as_deref()) {
                text.push_str(&line.to_string());
                text.push('\n');
                last = Some(uuid.clone());
            }
            added.push(uuid);
        }
    }
    if !text.is_empty() {
        write(&file, &text).map_err(|source| Failure::Io { file, source })?;
    }
    written.uuids.extend(added);
    written.last = last;
    drop(threads);
    Ok(())
}

/// Acrescenta o texto ao arquivo, criando a pasta dele se falta.
fn write(file: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(text.as_bytes())
}

/// A linha da mensagem, depois da linha `parent`; `None` numa mensagem sem nada que o Claude Code
/// mostre, como a que só tem avisos de hook.
fn line(message: &Message, turn: &Turn, cwd: &Path, parent: Option<&str>) -> Option<Value> {
    let blocks = blocks(&message.content, cwd);
    if blocks.is_empty() {
        return None;
    }
    let role = message.role.as_str();
    let content = match blocks.as_slice() {
        [block] if message.role == Role::User && block["type"] == "text" => block["text"].clone(),
        _ => Value::Array(blocks),
    };
    let mut body = json!({ "role": role, "content": content });
    if message.role == Role::Assistant {
        body["model"] = turn.model.model_id.clone().into();
    }
    Some(json!({
        "type": role,
        "message": body,
        "uuid": message.id.to_string(),
        "parentUuid": parent,
        "sessionId": message.thread_id.to_string(),
        "timestamp": timestamp(message.created_at),
        "cwd": cwd.display().to_string(),
    }))
}

/// Os blocos da mensagem no formato da Messages API, como o Claude Code os grava.
fn blocks(content: &[ContentBlock], cwd: &Path) -> Vec<Value> {
    as_text(content)
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(json!({ "type": "text", "text": text })),
            // The hooks read the text; the image stays in the thread's assets.
            ContentBlock::Attachment(attachment) => {
                Some(json!({ "type": "text", "text": attachment.as_inline_text() }))
            }
            ContentBlock::Comments(comments) => {
                Some(json!({ "type": "text", "text": comments.as_model_text() }))
            }
            ContentBlock::Image(image) => {
                Some(json!({ "type": "text", "text": format!("[image {}]", image.asset) }))
            }
            ContentBlock::Thinking(reasoning) => {
                thinking(reasoning).map(|text| json!({ "type": "thinking", "thinking": text }))
            }
            ContentBlock::ToolUse { id, name, input } => Some(json!({
                "type": "tool_use",
                "id": id,
                "name": tool_names::hook_name(name, input),
                "input": tool_names::hook_input(name, input, cwd),
            })),
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => Some(json!({
                "type": "tool_result",
                "tool_use_id": tool_use_id,
                "content": content,
                "is_error": is_error,
            })),
            ContentBlock::External(_)
            | ContentBlock::Hook(_)
            | ContentBlock::Settings(_)
            | ContentBlock::Cache(_)
            | ContentBlock::Machine(_) => None,
        })
        .collect()
}

/// O texto do raciocínio, quando ele tem um.
fn thinking(reasoning: &Reasoning) -> Option<String> {
    let text = match reasoning {
        Reasoning::Plain { thinking }
        | Reasoning::Anthropic { thinking, .. }
        | Reasoning::Gemini { thinking, .. } => thinking.clone(),
        Reasoning::Responses { summary, .. } => summary.join("\n"),
        Reasoning::AnthropicRedacted { .. } => String::new(),
    };
    (!text.is_empty()).then_some(text)
}

/// O instante em ISO 8601, em UTC e com os milissegundos, como no Claude Code.
fn timestamp(at: Timestamp) -> String {
    jiff::Timestamp::from_millisecond(at.as_millis()).map_or_else(
        |_| String::new(),
        |at| at.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
    )
}
