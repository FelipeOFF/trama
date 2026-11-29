//! O `trama thread`: as threads do workspace atual e o transcript de uma delas (H09).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::PathBuf;

use serde_json::{Value, json};
use trama_core::{
    Compaction, CompactionContent, ContentBlock, Message, Reasoning, Role, ThreadId, ThreadStatus,
    Timestamp, Turn, TurnState,
};
use trama_runtime::{
    Instance, Runtime, RuntimeError, ThreadSummary, ThreadTree, Transcript, TurnRecord,
};

use crate::args::{ThreadArgs, ThreadCommand};
use crate::extensions::{self, CurrentDirError};
use crate::output;

/// Por que o `trama thread` não mostrou o que foi pedido.
#[derive(Debug, thiserror::Error)]
enum ThreadError {
    #[error("{} não está em nenhum workspace do Trama", .0.display())]
    NoWorkspace(PathBuf),
    #[error(transparent)]
    CurrentDir(#[from] CurrentDirError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: ThreadArgs) -> u8 {
    let command = match args.command {
        command @ (ThreadCommand::List { .. } | ThreadCommand::Show { .. }) => command,
        command => return crate::isolation::thread(command).await,
    };
    match execute(command).await {
        Ok(shown) => {
            extensions::print(&shown);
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
            let dir = extensions::current_dir()?;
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
            let tree = runtime.thread_tree(thread).await?;
            Ok(if json {
                let placed = runtime.tool_environments(thread).await?;
                let mut shown = show_json(&transcript, &tree);
                with_environments(&mut shown, &placed);
                format!("{shown}\n")
            } else {
                transcript_text(&transcript, Some(&tree))
            })
        }
        // Os comandos do checkout isolado saem antes, em `run`.
        _ => Ok(String::new()),
    }
}

/// Uma linha por thread: o id, o status e o título, com cada thread filha recuada abaixo da mãe
/// (H11).
fn list_text(threads: &[ThreadSummary]) -> String {
    let mut depths: HashMap<ThreadId, usize> = HashMap::new();
    let mut text = String::new();
    for summary in threads {
        let depth = summary
            .parent
            .and_then(|parent| depths.get(&parent))
            .map_or(0, |depth| depth + 1);
        depths.insert(summary.thread.id, depth);
        let _ = writeln!(
            text,
            "{}{}  {}  {}",
            "  ".repeat(depth),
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
                "parent": summary.parent.map(|parent| parent.to_string()),
                "checkout": summary.thread.checkout_id.to_string(),
                "created_at": summary.thread.created_at.as_millis(),
                "updated_at": summary.thread.updated_at.as_millis(),
                "last_prompted_at": summary.thread.last_prompted_at.map(Timestamp::as_millis),
            })
        })
        .collect()
}

/// O cabeçalho da thread, a árvore de threads mãe e filhas, quando ela está numa (H11), e, por
/// turno, o estado, o modelo, as mensagens e os marcadores das compactações, cada um depois da
/// última mensagem que ele troca. O marcador que troca mensagens de um turno anterior abre o turno.
fn transcript_text(transcript: &Transcript, tree: Option<&ThreadTree>) -> String {
    let thread = &transcript.thread;
    let mut text = format!(
        "thread {} · {} · {}\n",
        thread.id,
        title(thread.title.as_deref()),
        status_name(status(transcript))
    );
    if let Some(tree) = tree.filter(|tree| !tree.children.is_empty()) {
        text.push_str("\nárvore:\n");
        tree_text(&mut text, tree, thread.id, 0);
    }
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

/// Uma linha por thread da árvore, com as filhas recuadas e a thread mostrada marcada.
fn tree_text(text: &mut String, tree: &ThreadTree, shown: ThreadId, depth: usize) {
    let thread = &tree.summary.thread;
    let mark = if thread.id == shown {
        "  ← esta thread"
    } else {
        ""
    };
    let _ = writeln!(
        text,
        "{}{} · {} · {}{mark}",
        "  ".repeat(depth),
        thread.id,
        title(thread.title.as_deref()),
        status_name(tree.summary.status)
    );
    for child in &tree.children {
        tree_text(text, child, shown, depth + 1);
    }
}

/// O transcript em JSON, com a mãe da thread e a árvore de threads mãe e filhas (H11).
fn show_json(transcript: &Transcript, tree: &ThreadTree) -> Value {
    let mut shown = transcript_json(transcript);
    let parent = find(tree, transcript.thread.id).and_then(|node| node.summary.parent);
    shown["thread"]["parent"] = json!(parent.map(|parent| parent.to_string()));
    shown["tree"] = tree_json(tree);
    shown
}

/// Põe em cada bloco `tool_use` o ambiente onde a chamada rodou (R15), `null` numa chamada sem
/// registro, como as de antes dele.
fn with_environments(shown: &mut Value, placed: &BTreeMap<String, String>) {
    let turns = shown["turns"].as_array_mut().into_iter().flatten();
    let messages = turns.flat_map(|turn| turn["messages"].as_array_mut().into_iter().flatten());
    let blocks =
        messages.flat_map(|message| message["content"].as_array_mut().into_iter().flatten());
    for block in blocks.filter(|block| block["type"] == "tool_use") {
        let environment = block["id"].as_str().and_then(|id| placed.get(id)).cloned();
        block["environment"] = json!(environment);
    }
}

fn tree_json(tree: &ThreadTree) -> Value {
    let thread = &tree.summary.thread;
    json!({
        "id": thread.id.to_string(),
        "title": thread.title,
        "status": status_name(tree.summary.status),
        "children": tree.children.iter().map(tree_json).collect::<Vec<_>>(),
    })
}

/// O nó da thread na árvore.
fn find(tree: &ThreadTree, thread: ThreadId) -> Option<&ThreadTree> {
    if tree.summary.thread.id == thread {
        return Some(tree);
    }
    tree.children.iter().find_map(|child| find(child, thread))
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
        CompactionContent::Soft { truncated } => calls_line(
            "truncadas",
            truncated.iter().map(|call| (&call.tool, &call.tool_use_id)),
        )
        .unwrap_or_default(),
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
        CompactionContent::Soft { truncated } => (json!([]), json!(truncated)),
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
        ContentBlock::Hook(notice) => format!("[{}]", crate::output::hook_notice(notice)),
        ContentBlock::Settings(change) => crate::output::settings_change(change)
            .iter()
            .map(|line| format!("[{line}]"))
            .collect::<Vec<_>>()
            .join("\n"),
        ContentBlock::Cache(event) => format!("[{}]", crate::cache_event::describe(event)),
        ContentBlock::Machine(load) => format!("[{}]", crate::machine_load::describe(load)),
        ContentBlock::Image(image) => format!("[image {}]", image.asset),
        ContentBlock::Attachment(attachment) => {
            format!("[attachment {}]\n{}", attachment.name, attachment.text)
        }
        ContentBlock::Comments(comments) => comments.as_model_text(),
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
