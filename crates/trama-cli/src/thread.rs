//! O `trama thread`: as threads do workspace atual e o transcript de uma delas (H09).

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::PathBuf;

use serde_json::{Value, json};
use trama_core::{
    Compaction, CompactionContent, ContentBlock, Message, Reasoning, Role, ThreadStatus, Timestamp,
    Turn, TurnState,
};
use trama_runtime::{Instance, Runtime, RuntimeError, ThreadSummary, Transcript, TurnRecord};

use crate::args::{ThreadArgs, ThreadCommand};
use crate::output;

/// Por que o `trama thread` não mostrou o que foi pedido.
#[derive(Debug, thiserror::Error)]
enum ThreadError {
    #[error("{} não está em nenhum workspace do Trama", .0.display())]
    NoWorkspace(PathBuf),
    #[error("não foi possível ler o diretório atual: {0}")]
    CurrentDir(io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: ThreadArgs) -> u8 {
    match execute(args.command).await {
        Ok(shown) => {
            let mut out = io::stdout().lock();
            // Um stdout fechado, como num pipe, não muda o desfecho.
            let _ = out.write_all(shown.as_bytes());
            let _ = out.flush();
            output::COMPLETED
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
    }
}

async fn execute(command: ThreadCommand) -> Result<String, ThreadError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    match command {
        ThreadCommand::List { json } => {
            let dir = std::env::current_dir().map_err(ThreadError::CurrentDir)?;
            let opened = runtime
                .existing_workspace(&dir)
                .await?
                .ok_or(ThreadError::NoWorkspace(dir))?;
            let threads = runtime.threads(opened.workspace.id).await?;
            Ok(if json {
                format!("{}\n", list_json(&threads))
            } else {
                list_text(&threads)
            })
        }
        ThreadCommand::Show { thread, json } => {
            let transcript = runtime.transcript(thread).await?;
            Ok(if json {
                format!("{}\n", transcript_json(&transcript))
            } else {
                transcript_text(&transcript)
            })
        }
    }
}

/// Uma linha por thread: o id, o status e o título.
fn list_text(threads: &[ThreadSummary]) -> String {
    let mut text = String::new();
    for summary in threads {
        let _ = writeln!(
            text,
            "{}  {}  {}",
            summary.thread.id,
            status_name(summary.status),
            title(summary.thread.title.as_deref())
        );
    }
    text
}

fn list_json(threads: &[ThreadSummary]) -> Value {
    threads
        .iter()
        .map(|summary| {
            json!({
                "id": summary.thread.id.to_string(),
                "title": summary.thread.title,
                "status": status_name(summary.status),
                "checkout": summary.thread.checkout_id.to_string(),
                "created_at": summary.thread.created_at.as_millis(),
                "updated_at": summary.thread.updated_at.as_millis(),
                "last_prompted_at": summary.thread.last_prompted_at.map(Timestamp::as_millis),
            })
        })
        .collect()
}

/// O cabeçalho da thread e, por turno, o estado, o modelo, as mensagens e os marcadores das
/// compactações, cada um depois da última mensagem que ele troca. O marcador que troca mensagens
/// de um turno anterior abre o turno.
fn transcript_text(transcript: &Transcript) -> String {
    let thread = &transcript.thread;
    let mut text = format!(
        "thread {} · {} · {}\n",
        thread.id,
        title(thread.title.as_deref()),
        status_name(status(transcript))
    );
    for record in &transcript.turns {
        let _ = write!(text, "\n── {}\n", turn_heading(&record.turn));
        let earlier = record.compactions.iter().filter(|compaction| {
            !record
                .messages
                .iter()
                .any(|message| message.id == compaction.through)
        });
        earlier.for_each(|compaction| text.push_str(&compaction_text(compaction)));
        for message in &record.messages {
            let _ = write!(
                text,
                "\n{}:\n{}\n",
                role_name(message.role),
                message_text(message)
            );
            markers_after(record, message).for_each(|compaction| {
                text.push_str(&compaction_text(compaction));
            });
        }
    }
    text
}

/// Os marcadores do turno que trocam as mensagens até esta.
fn markers_after<'a>(
    record: &'a TurnRecord,
    message: &'a Message,
) -> impl Iterator<Item = &'a Compaction> {
    record
        .compactions
        .iter()
        .filter(move |compaction| compaction.through == message.id)
}

/// O marcador de uma compactação: como ela foi feita e o resumo, quando ele pode ser lido, ou as
/// calls que o Jev tirou e truncou.
fn compaction_text(compaction: &Compaction) -> String {
    let detail = match &compaction.content {
        CompactionContent::Jev { removed, truncated } => [
            calls_line(
                "removidas",
                removed.iter().map(|call| (&call.tool, &call.tool_use_id)),
            ),
            calls_line(
                "truncadas",
                truncated.iter().map(|call| (&call.tool, &call.tool_use_id)),
            ),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n"),
        content => content
            .readable_summary()
            .map_or("(resumo cifrado pela OpenAI)", str::trim_end)
            .to_owned(),
    };
    format!(
        "\n── compactação · {} · os requests seguintes partem daqui\n{detail}\n",
        output::compaction_label(compaction.content.method())
    )
}

/// Uma linha com as calls, cada uma pela tool e pelo id, ou nenhuma linha sem calls.
fn calls_line<'a>(
    label: &str,
    calls: impl Iterator<Item = (&'a String, &'a String)>,
) -> Option<String> {
    let calls: Vec<String> = calls.map(|(tool, id)| format!("{tool} ({id})")).collect();
    (!calls.is_empty()).then(|| format!("{label}: {}", calls.join(", ")))
}

fn transcript_json(transcript: &Transcript) -> Value {
    let thread = &transcript.thread;
    let turns: Vec<Value> = transcript
        .turns
        .iter()
        .map(|record| {
            let mut turn = turn_json(&record.turn);
            turn["messages"] = record.messages.iter().map(message_json).collect();
            turn["compactions"] = record.compactions.iter().map(compaction_json).collect();
            turn
        })
        .collect();
    json!({
        "thread": {
            "id": thread.id.to_string(),
            "title": thread.title,
            "status": status_name(status(transcript)),
            "archived": thread.archived,
            "workspace": thread.workspace_id.to_string(),
            "checkout": thread.checkout_id.to_string(),
            "created_at": thread.created_at.as_millis(),
            "updated_at": thread.updated_at.as_millis(),
            "last_prompted_at": thread.last_prompted_at.map(Timestamp::as_millis),
        },
        "turns": turns,
    })
}

fn turn_json(turn: &Turn) -> Value {
    let (stop_reason, failure) = output::ending(&turn.state);
    json!({
        "id": turn.id.to_string(),
        "index": turn.index,
        "state": turn.state.as_str(),
        "stop_reason": stop_reason,
        "failure": failure,
        "model": {
            "provider": turn.model.provider_id,
            "model": turn.model.model_id,
            "effort": turn.model.effort,
        },
        "usage": turn.usage.map(output::usage),
        "started_at": turn.started_at.as_millis(),
        "finished_at": turn.finished_at.map(Timestamp::as_millis),
    })
}

fn message_json(message: &Message) -> Value {
    json!({
        "id": message.id.to_string(),
        "role": message.role.as_str(),
        "content": message.content,
        "created_at": message.created_at.as_millis(),
    })
}

fn compaction_json(compaction: &Compaction) -> Value {
    let (removed, truncated) = match &compaction.content {
        CompactionContent::Jev { removed, truncated } => (json!(removed), json!(truncated)),
        _ => (json!([]), json!([])),
    };
    json!({
        "id": compaction.id.to_string(),
        "method": compaction.content.method().as_str(),
        "through": compaction.through.to_string(),
        "response_prefix": compaction.content.response_prefix(),
        "summary": compaction.content.readable_summary(),
        "removed": removed,
        "truncated": truncated,
        "created_at": compaction.created_at.as_millis(),
    })
}

/// O status da thread, derivado do último turno do transcript.
fn status(transcript: &Transcript) -> ThreadStatus {
    ThreadStatus::derive(transcript.turns.last().map(|record| &record.turn.state))
}

const fn status_name(status: ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => "idle",
        ThreadStatus::Running => "running",
        ThreadStatus::Failed => "failed",
    }
}

fn title(title: Option<&str>) -> &str {
    title.unwrap_or("(sem título)")
}

/// `turno N · estado[ · motivo] · provider/modelo`, com o turno contado a partir de 1.
fn turn_heading(turn: &Turn) -> String {
    let detail = match &turn.state {
        TurnState::Completed { stop } => Some(stop.as_str().to_owned()),
        TurnState::Failed {
            category, message, ..
        } => Some(format!("{}: {message}", category.as_str())),
        _ => None,
    };
    let mut heading = format!("turno {} · {}", turn.index + 1, turn.state.as_str());
    if let Some(detail) = detail {
        let _ = write!(heading, " · {detail}");
    }
    let _ = write!(
        heading,
        " · {}/{}",
        turn.model.provider_id, turn.model.model_id
    );
    if let Some(effort) = turn.model.effort {
        let _ = write!(heading, "[effort={}]", effort.as_str());
    }
    heading
}

const fn role_name(role: Role) -> &'static str {
    match role {
        Role::System => "sistema",
        Role::User => "pessoa",
        Role::Assistant => "assistente",
    }
}

/// Os blocos da mensagem como texto, um por linha; o conteúdo externo vira o texto que um
/// provider leria.
fn message_text(message: &Message) -> String {
    trama_core::external::as_text(&message.content)
        .iter()
        .filter_map(block_text)
        .collect::<Vec<_>>()
        .join("\n")
}

fn block_text(block: &ContentBlock) -> Option<String> {
    let text = match block {
        ContentBlock::Text { text } => text.trim_end_matches('\n').to_owned(),
        ContentBlock::Thinking(reasoning) => reasoning_text(reasoning),
        ContentBlock::ToolUse { name, input, .. } => format!("[tool {name}] {input}"),
        ContentBlock::ToolResult {
            content, is_error, ..
        } => {
            let label = if *is_error {
                "erro da tool"
            } else {
                "resultado"
            };
            format!("[{label}] {}", content.trim_end_matches('\n'))
        }
        ContentBlock::External(_) => return None,
    };
    Some(text)
}

fn reasoning_text(reasoning: &Reasoning) -> String {
    let thinking = match reasoning {
        Reasoning::Plain { thinking }
        | Reasoning::Anthropic { thinking, .. }
        | Reasoning::Gemini { thinking, .. } => thinking.clone(),
        Reasoning::Responses { summary, .. } => summary.join("\n"),
        Reasoning::AnthropicRedacted { .. } => String::new(),
    };
    if thinking.is_empty() {
        "[raciocínio]".to_owned()
    } else {
        format!("[raciocínio] {thinking}")
    }
}

#[cfg(test)]
#[path = "thread_tests.rs"]
mod tests;
