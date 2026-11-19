//! O freio de repetição do turno de provider (H15), como na referência: sem teto fixo de rodadas,
//! a mesma tool com a mesma entrada em 3 rodadas seguidas, sem mudança no disco, gera um aviso;
//! mais 2 rodadas sem edição bem-sucedida encerram o turno.
//!
//! Antes do aviso, o runtime também confere mudanças externas no checkout. Depois dele, vale
//! a edição bem-sucedida, inclusive numa tentativa que precisou de retry.

use serde_json::Value;
use trama_core::{ContentBlock, Role};
use trama_db::Transcript;

use crate::tools::ToolSet;

/// Em quantas rodadas seguidas a mesma chamada, sem mudança no disco, gera o aviso.
pub const REPEATS: u32 = 3;

/// Quantas rodadas depois do aviso, sem edição bem-sucedida, encerram o turno.
pub const AFTER_WARNING: u32 = 2;

/// Uma chamada de tool de uma rodada, como o freio a vê.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    pub input: Value,
    /// Se a chamada mudou arquivos: uma tool de edição que deu certo.
    pub edited: bool,
}

/// O que o turno faz depois de uma rodada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Segue para a próxima rodada.
    Continue,
    /// Avisa o modelo de que a tool `name` se repete, e segue.
    Warn { name: String },
    /// Encerra o turno: depois do aviso sobre `name`, nenhuma rodada editou.
    Stop { name: String },
}

/// O que o freio lembra das rodadas do turno.
#[derive(Debug, Default)]
pub struct RepeatGuard {
    /// As chamadas da última rodada e em quantas rodadas seguidas cada uma apareceu.
    streaks: Vec<(Call, u32)>,
    /// A tool do aviso e quantas rodadas passaram desde ele.
    warned: Option<(String, u32)>,
}

impl RepeatGuard {
    /// Uma mudança externa quebra a sequência anterior ao aviso. Depois dele, H15 exige uma
    /// edição bem-sucedida para recomeçar.
    pub fn disk_changed(&mut self) {
        if self.warned.is_none() {
            self.streaks.clear();
        }
    }

    /// Conta a rodada que acabou com estas chamadas.
    pub fn observe(&mut self, calls: &[Call]) -> Verdict {
        if calls.iter().any(|call| call.edited) {
            *self = Self::default();
            return Verdict::Continue;
        }
        let mut streaks: Vec<(Call, u32)> = Vec::new();
        for call in calls {
            if streaks.iter().any(|(seen, _)| seen == call) {
                continue;
            }
            let before = self
                .streaks
                .iter()
                .find(|(seen, _)| seen == call)
                .map_or(0, |(_, rounds)| *rounds);
            streaks.push((call.clone(), before + 1));
        }
        self.streaks = streaks;
        if let Some((name, rounds)) = &mut self.warned {
            *rounds += 1;
            return if *rounds >= AFTER_WARNING {
                Verdict::Stop { name: name.clone() }
            } else {
                Verdict::Continue
            };
        }
        let Some((call, _)) = self.streaks.iter().find(|(_, rounds)| *rounds >= REPEATS) else {
            return Verdict::Continue;
        };
        self.warned = Some((call.name.clone(), 0));
        Verdict::Warn {
            name: call.name.clone(),
        }
    }
}

/// As chamadas da última rodada do turno em curso, lidas do transcript: as tool calls da última
/// resposta do assistente e se cada uma editou com sucesso.
pub fn last_round(transcript: &Transcript, tools: &ToolSet) -> Vec<Call> {
    let Some(record) = transcript.turns.last() else {
        return Vec::new();
    };
    let messages = &record.messages;
    let Some(asked) = messages.iter().rposition(|message| {
        message.role == Role::Assistant
            && message
                .content
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolUse { .. }))
    }) else {
        return Vec::new();
    };
    let succeeded = |id: &str| {
        messages[asked + 1..]
            .iter()
            .flat_map(|message| &message.content)
            .any(|block| {
                matches!(block, ContentBlock::ToolResult { tool_use_id, is_error: false, .. }
                    if tool_use_id == id)
            })
    };
    messages[asked]
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, input } => Some(Call {
                name: name.clone(),
                input: input.clone(),
                edited: tools.get(name).is_some_and(|tool| tool.edits_files()) && succeeded(id),
            }),
            _ => None,
        })
        .collect()
}

/// O aviso que o modelo lê na rodada seguinte.
pub fn warning(name: &str) -> String {
    format!(
        "Repeated tool call: `{name}` ran with the same input in {REPEATS} rounds in a row, and \
         nothing changed on disk in between. Change your approach before the next round. If the \
         next {AFTER_WARNING} rounds make no successful edit, this turn ends."
    )
}

/// O aviso que fecha o turno.
pub fn stopped(name: &str) -> String {
    format!(
        "Tool call loop stopped: after the warning about `{name}`, {AFTER_WARNING} more rounds \
         went by without a successful edit, so the turn ended here without another request to \
         the model."
    )
}

#[cfg(test)]
#[path = "repeat_guard_tests.rs"]
mod tests;
