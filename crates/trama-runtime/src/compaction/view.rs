//! A thread como o request a lê depois das compactações (H27): as mensagens depois do último
//! marcador que o provider sabe ler, com o conteúdo dele no lugar das que ficaram para trás.

use trama_core::{
    Compaction, CompactionContent, ContentBlock, Message, MessageId, NativeCompaction, Role,
};

use super::NativeApi;
use crate::projection;

/// O que abre a conversa do request no lugar das mensagens que um resumo troca.
const SUMMARY_INTRO: &str = "This conversation was compacted to fit the context window. The \
summary below replaces its earlier part; continue the work from where it stopped.";

/// As mensagens que o request leva e o começo compactado que vem antes delas.
#[derive(Debug, Default)]
pub struct View {
    /// As mensagens, em ordem, com cada tool call respondida.
    pub messages: Vec<Message>,
    /// O começo compactado pelo provider, quando o marcador aplicado é nativo da API dele.
    pub native: Option<NativeCompaction>,
    /// A última mensagem que o marcador aplicado troca, se algum foi aplicado.
    pub through: Option<MessageId>,
}

/// A thread vista de `messages`, as mensagens da thread em ordem, com o último dos `compactions`
/// que o provider sabe ler e que troca alguma delas.
///
/// O resumo serve a todo provider, e o da Anthropic, que é texto, vale como resumo fora dela; o
/// item cifrado da Responses só serve à Responses. Sem marcador, as mensagens vão todas.
pub fn of(mut messages: Vec<Message>, compactions: &[Compaction], api: Option<NativeApi>) -> View {
    let applied = compactions.iter().rev().find_map(|compaction| {
        let start = start(&compaction.content, api)?;
        let index = messages
            .iter()
            .position(|message| message.id == compaction.through)?;
        Some((
            index,
            start,
            compaction.through,
            compaction.content.response_prefix(),
        ))
    });
    let Some((index, start, through, prefix)) = applied else {
        return View {
            messages: projection::messages(messages, &[]),
            ..View::default()
        };
    };
    let mut kept = messages.split_off(index + 1);
    let pending_calls = drop_response_prefix(&mut kept, prefix);
    if prefix == 0 {
        drop_orphan_results(&mut kept);
    }
    let replaced = messages.swap_remove(index);
    let mut messages = projection::messages(kept, &pending_calls);
    let native = match start {
        Start::Native(native) => Some(native),
        Start::Summary(summary) => {
            open_with_summary(&mut messages, &summary, replaced);
            None
        }
    };
    View {
        messages,
        native,
        through: Some(through),
    }
}

/// Como o marcador abre a conversa do request.
enum Start {
    Native(NativeCompaction),
    Summary(String),
}

/// O começo que o conteúdo dá ao provider da API `api`, ou `None` quando ele não sabe ler.
fn start(content: &CompactionContent, api: Option<NativeApi>) -> Option<Start> {
    match content {
        CompactionContent::Summary { text } => Some(Start::Summary(text.clone())),
        CompactionContent::Native { native, .. } => match (native, api) {
            (NativeCompaction::Anthropic { .. }, Some(NativeApi::Anthropic))
            | (NativeCompaction::Responses { .. }, Some(NativeApi::Responses)) => {
                Some(Start::Native(native.clone()))
            }
            (NativeCompaction::Anthropic { content }, _) => Some(Start::Summary(content.clone())),
            (NativeCompaction::Responses { .. }, _) => None,
        },
    }
}

fn drop_response_prefix(kept: &mut Vec<Message>, prefix: usize) -> Vec<String> {
    if prefix == 0 {
        return Vec::new();
    }
    let Some(first) = kept
        .first_mut()
        .filter(|first| first.role == Role::Assistant)
    else {
        return Vec::new();
    };
    let count = prefix.min(first.content.len());
    let calls = first
        .content
        .drain(..count)
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, .. } => Some(id),
            _ => None,
        })
        .collect();
    kept.retain(|message| !message.content.is_empty());
    calls
}

/// Tira da primeira mensagem da pessoa os resultados de tool calls que ficaram para trás.
fn drop_orphan_results(kept: &mut Vec<Message>) {
    let Some(first) = kept.first_mut().filter(|first| first.role == Role::User) else {
        return;
    };
    first
        .content
        .retain(|block| !matches!(block, ContentBlock::ToolResult { .. }));
    if first.content.is_empty() {
        kept.remove(0);
    }
}

/// Abre as mensagens com o resumo: no começo da primeira mensagem da pessoa, ou numa mensagem
/// dela só com o resumo quando a conversa segue pelo assistente ou acabou no corte. A mensagem
/// nova é feita a partir da última que o resumo troca, que não vai ao request.
fn open_with_summary(messages: &mut Vec<Message>, summary: &str, replaced: Message) {
    let block = ContentBlock::Text {
        text: format!("{SUMMARY_INTRO}\n\n<summary>\n{summary}\n</summary>"),
    };
    match messages.first_mut() {
        Some(first) if first.role == Role::User => first.content.insert(0, block),
        _ => {
            let message = Message {
                id: MessageId::new(),
                role: Role::User,
                content: vec![block],
                ..replaced
            };
            messages.insert(0, message);
        }
    }
}
