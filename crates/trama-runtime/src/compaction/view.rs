//! A thread como o request a lê depois das compactações (H27): as mensagens depois do último
//! marcador que o provider sabe ler, com o conteúdo dele no lugar das que ficaram para trás. O
//! marcador do Jev não troca nada: ele tira e trunca tool calls da thread como os marcadores
//! anteriores a deixam.

use trama_core::{
    Compaction, CompactionContent, ContentBlock, Message, MessageId, NativeCompaction, RemovedCall,
    Role, TruncatedCall,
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
/// item cifrado da Responses só serve à Responses. O marcador do Jev serve a todos e vale sobre a
/// thread vista dos marcadores anteriores a ele. Sem marcador, as mensagens vão todas.
pub fn of(messages: Vec<Message>, compactions: &[Compaction], api: Option<NativeApi>) -> View {
    let applied = compactions
        .iter()
        .enumerate()
        .rev()
        .find_map(|(at, compaction)| {
            let start = start(&compaction.content, api)?;
            let index = messages
                .iter()
                .position(|message| message.id == compaction.through)?;
            Some((at, index, start, compaction))
        });
    match applied {
        None => View {
            messages: projection::messages(messages, &[]),
            ..View::default()
        },
        Some((at, _, Start::Edit(removed, truncated), compaction)) => {
            let mut view = of(messages, &compactions[..at], api);
            edit(&mut view.messages, removed, truncated);
            view.through = Some(compaction.through);
            view
        }
        Some((_, index, Start::Replace(replacement), compaction)) => {
            replaced(messages, index, replacement, compaction)
        }
    }
}

/// A thread com as mensagens até a de `index`, a última que o marcador troca, no lugar dele.
fn replaced(
    mut messages: Vec<Message>,
    index: usize,
    replacement: Replacement,
    compaction: &Compaction,
) -> View {
    let prefix = compaction.content.response_prefix();
    let mut kept = messages.split_off(index + 1);
    let pending_calls = drop_response_prefix(&mut kept, prefix);
    if prefix == 0 {
        drop_orphan_results(&mut kept);
    }
    let replaced = messages.swap_remove(index);
    let mut messages = projection::messages(kept, &pending_calls);
    let native = match replacement {
        Replacement::Native(native) => Some(native),
        Replacement::Summary(summary) => {
            open_with_summary(&mut messages, &summary, replaced);
            None
        }
    };
    View {
        messages,
        native,
        through: Some(compaction.through),
    }
}

/// O que o marcador faz com a thread.
enum Start<'a> {
    /// Troca as mensagens até ele.
    Replace(Replacement),
    /// Tira e trunca tool calls, como o Jev decidiu.
    Edit(&'a [RemovedCall], &'a [TruncatedCall]),
}

/// Como o marcador que troca as mensagens abre a conversa do request.
enum Replacement {
    Native(NativeCompaction),
    Summary(String),
}

/// O que o conteúdo faz com a thread no provider da API `api`, ou `None` quando ele não sabe ler.
fn start(content: &CompactionContent, api: Option<NativeApi>) -> Option<Start<'_>> {
    let replacement = match content {
        CompactionContent::Summary { text } => Replacement::Summary(text.clone()),
        CompactionContent::Native { native, .. } => match (native, api) {
            (NativeCompaction::Anthropic { .. }, Some(NativeApi::Anthropic))
            | (NativeCompaction::Responses { .. }, Some(NativeApi::Responses)) => {
                Replacement::Native(native.clone())
            }
            (NativeCompaction::Anthropic { content }, _) => Replacement::Summary(content.clone()),
            (NativeCompaction::Responses { .. }, _) => return None,
        },
        CompactionContent::Jev { removed, truncated } => {
            return Some(Start::Edit(removed, truncated));
        }
    };
    Some(Start::Replace(replacement))
}

/// Tira das mensagens as tool calls que o Jev removeu, com os resultados delas, e põe o que ele
/// guardou no lugar dos resultados que ele truncou. A mensagem que perde blocos e fica sem texto
/// nem tool sai, como na lib.
fn edit(messages: &mut Vec<Message>, removed: &[RemovedCall], truncated: &[TruncatedCall]) {
    let is_removed = |id: &str| removed.iter().any(|call| call.tool_use_id == id);
    messages.retain_mut(|message| {
        let before = message.content.len();
        message
            .content
            .retain(|block| call_of(block).is_none_or(|id| !is_removed(id)));
        for block in &mut message.content {
            if let ContentBlock::ToolResult {
                tool_use_id,
                content,
                ..
            } = block
                && let Some(call) = truncated
                    .iter()
                    .find(|call| call.tool_use_id == *tool_use_id)
            {
                content.clone_from(&call.content);
            }
        }
        message.content.len() == before || message.content.iter().any(carries_content)
    });
}

/// A tool call de um bloco de tool use ou de tool result.
fn call_of(block: &ContentBlock) -> Option<&str> {
    match block {
        ContentBlock::ToolUse { id, .. } => Some(id),
        ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id),
        _ => None,
    }
}

/// Se o bloco é conteúdo para a lib: texto não vazio, tool ou conteúdo externo. O raciocínio e os
/// avisos sozinhos não seguram a mensagem.
fn carries_content(block: &ContentBlock) -> bool {
    match block {
        ContentBlock::Text { text } => !text.trim().is_empty(),
        other => !matches!(
            other,
            ContentBlock::Thinking(_)
                | ContentBlock::Hook(_)
                | ContentBlock::Settings(_)
                | ContentBlock::Cache(_)
        ),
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
