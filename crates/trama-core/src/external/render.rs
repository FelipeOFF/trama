//! O conteúdo externo em texto, para um provider ler a thread.

use std::borrow::Cow;

use serde_json::Value;

use super::{
    DiffChange, ExternalBlock, ExternalContent, ExternalTerminal, ExternalToolCall, MessageKind,
    Plan, PlanStatus, TerminalExit, ToolCallSection, ToolCallStatus,
};
use crate::ContentBlock;

/// Os blocos como um provider os lê: cada sequência de blocos externos vira um bloco de texto, e os
/// outros passam como estão. Uma sequência que não rende texto some.
///
/// Rendem texto as mensagens do agente, os cards de tool call, com a entrada, a saída (inclusive a
/// dos terminais que o card mostra) e o diff, e o plano. Ficam de fora o pensamento, as mensagens
/// da pessoa, que o transcript do Trama já tem, os avisos e o estado da sessão.
pub fn as_text(blocks: &[ContentBlock]) -> Cow<'_, [ContentBlock]> {
    if !blocks
        .iter()
        .any(|block| matches!(block, ContentBlock::External(_)))
    {
        return Cow::Borrowed(blocks);
    }
    let terminals: Vec<&ExternalTerminal> = blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::External(ExternalBlock::Terminal(terminal)) => Some(terminal),
            _ => None,
        })
        .collect();
    let mut readable = Vec::new();
    let mut run = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::External(external) => run.extend(render(external, &terminals)),
            other => {
                close_run(&mut run, &mut readable);
                readable.push(other.clone());
            }
        }
    }
    close_run(&mut run, &mut readable);
    Cow::Owned(readable)
}

/// Junta os textos da sequência num bloco só.
fn close_run(run: &mut Vec<String>, readable: &mut Vec<ContentBlock>) {
    if !run.is_empty() {
        readable.push(ContentBlock::Text {
            text: run.join("\n\n"),
        });
        run.clear();
    }
}

/// O texto de um bloco externo, se ele rende algum.
fn render(block: &ExternalBlock, terminals: &[&ExternalTerminal]) -> Option<String> {
    match block {
        ExternalBlock::Message(message) => match message.kind {
            MessageKind::Agent if !message.content.is_empty() => Some(content(&message.content)),
            MessageKind::Agent | MessageKind::User | MessageKind::Thought => None,
        },
        ExternalBlock::ToolCall(card) => Some(tool_call(card, terminals)),
        ExternalBlock::Plan(plan) if !plan.content.is_empty() => Some(plan_text(plan)),
        ExternalBlock::Plan(_)
        | ExternalBlock::Terminal(_)
        | ExternalBlock::Notice(_)
        | ExternalBlock::Compaction(_)
        | ExternalBlock::Subagent(_)
        | ExternalBlock::SessionMessage(_)
        | ExternalBlock::Session(_) => None,
    }
}

fn content(parts: &[ExternalContent]) -> String {
    let parts: Vec<String> = parts.iter().map(part).collect();
    parts.join("\n\n")
}

fn part(part: &ExternalContent) -> String {
    match part {
        ExternalContent::Text { text } => text.clone(),
        ExternalContent::Image { mime_type, .. } => format!("[imagem {mime_type}]"),
        ExternalContent::Audio { mime_type, .. } => format!("[áudio {mime_type}]"),
        ExternalContent::ResourceLink { uri, name, .. } => format!("[{name}]({uri})"),
        ExternalContent::TextResource { uri, text, .. } => format!("{uri}:\n{}", fenced("", text)),
        ExternalContent::BlobResource { uri, .. } => format!("[recurso {uri}]"),
    }
}

fn tool_call(card: &ExternalToolCall, terminals: &[&ExternalTerminal]) -> String {
    let label = card
        .title
        .as_deref()
        .or(card.name.as_deref())
        .unwrap_or(card.tool_call_id.as_str());
    let mut lines = vec![format!(
        "Chamada de ferramenta: {label} ({})",
        status(card.status)
    )];
    if !card.locations.is_empty() {
        let locations: Vec<String> = card
            .locations
            .iter()
            .map(|location| match location.line {
                Some(line) => format!("{}:{line}", location.path),
                None => location.path.clone(),
            })
            .collect();
        lines.push(format!("Arquivos: {}", locations.join(", ")));
    }
    if let Some(input) = &card.raw_input {
        lines.push("Entrada:".to_owned());
        lines.push(fenced("json", &pretty(input)));
    }
    let mut output = Vec::new();
    let mut diffs = Vec::new();
    for section in &card.sections {
        match section {
            ToolCallSection::Content(content) => output.push(part(content)),
            ToolCallSection::Terminal { terminal_id } => output.extend(
                terminals
                    .iter()
                    .find(|terminal| terminal.terminal_id == *terminal_id)
                    .map(|terminal| terminal_text(terminal)),
            ),
            ToolCallSection::Subagent { session_id } => {
                output.push(format!("subagente {session_id}"));
            }
            ToolCallSection::Diff(diff) => diffs.push(match &diff.patch {
                Some(patch) => fenced("diff", patch),
                None => fenced("", &changes(&diff.changes)),
            }),
        }
    }
    if !output.is_empty() {
        lines.push("Saída:".to_owned());
        lines.push(fenced("", &output.join("\n\n")));
    } else if let Some(raw) = &card.raw_output {
        lines.push("Saída:".to_owned());
        lines.push(match raw {
            Value::String(text) => fenced("", text),
            other => fenced("json", &pretty(other)),
        });
    }
    for diff in diffs {
        lines.push("Alterações:".to_owned());
        lines.push(diff);
    }
    lines.join("\n")
}

const fn status(status: ToolCallStatus) -> &'static str {
    match status {
        ToolCallStatus::Pending => "pendente",
        ToolCallStatus::InProgress => "em andamento",
        ToolCallStatus::Paused => "pausada",
        ToolCallStatus::Completed => "concluída",
        ToolCallStatus::Failed => "falhou",
        ToolCallStatus::Cancelled => "cancelada",
    }
}

fn changes(changes: &[DiffChange]) -> String {
    let lines: Vec<String> = changes
        .iter()
        .map(|change| match change {
            DiffChange::Add { path } => format!("adicionado {path}"),
            DiffChange::Delete { path } => format!("apagado {path}"),
            DiffChange::Modify { path } => format!("modificado {path}"),
            DiffChange::Move { old_path, path } => format!("movido {old_path} para {path}"),
            DiffChange::Copy { old_path, path } => format!("copiado {old_path} para {path}"),
        })
        .collect();
    lines.join("\n")
}

/// O terminal como a tela mostra: o comando, a saída sem sequências de controle e como terminou.
fn terminal_text(terminal: &ExternalTerminal) -> String {
    let mut lines = Vec::new();
    if let Some(command) = &terminal.command {
        lines.push(format!("$ {command}"));
    }
    let screen = screen(&terminal.output);
    let screen = screen.trim_end_matches('\n');
    if !screen.is_empty() {
        lines.push(screen.to_owned());
    }
    match &terminal.exit_status {
        Some(TerminalExit {
            exit_code: Some(code),
            ..
        }) => lines.push(format!("(saiu com {code})")),
        Some(TerminalExit {
            signal: Some(signal),
            ..
        }) => lines.push(format!("(morto por {signal})")),
        Some(_) => lines.push("(terminou)".to_owned()),
        None => {}
    }
    lines.join("\n")
}

/// A saída como texto: sem as sequências de escape e, em cada linha, só o que ficou depois do
/// último retorno de carro, como numa barra de progresso.
fn screen(output: &[u8]) -> String {
    let text = without_escapes(&String::from_utf8_lossy(output)).replace("\r\n", "\n");
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| {
            line.rsplit('\r')
                .find(|piece| !piece.is_empty())
                .unwrap_or("")
        })
        .collect();
    lines.join("\n")
}

/// O texto sem as sequências de escape ANSI: CSI (cores, cursor), OSC (título) e as de dois
/// caracteres.
fn without_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        if char != '\x1b' {
            plain.push(char);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for char in chars.by_ref() {
                    if ('@'..='~').contains(&char) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(char) = chars.next() {
                    if char == '\x07' {
                        break;
                    }
                    if char == '\x1b' {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    plain
}

fn plan_text(plan: &Plan) -> String {
    let mut lines = vec!["Plano:".to_owned()];
    let entries = match &plan.content {
        super::PlanContent::Markdown { markdown, .. } => return format!("Plano:\n{markdown}"),
        super::PlanContent::Items { entries } => entries,
    };
    for entry in entries {
        let (mark, note) = match entry.status {
            PlanStatus::Completed => ("x", ""),
            PlanStatus::Pending => (" ", ""),
            PlanStatus::InProgress => (" ", " (em andamento)"),
            PlanStatus::Cancelled => (" ", " (cancelado)"),
        };
        lines.push(format!("- [{mark}] {}{note}", entry.content));
    }
    lines.join("\n")
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

/// O texto num bloco de código, com uma cerca maior que qualquer sequência de crases dentro dele.
fn fenced(info: &str, text: &str) -> String {
    let text = text.trim_end_matches('\n');
    let longest = text
        .split(|char| char != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}{info}\n{text}\n{fence}")
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
