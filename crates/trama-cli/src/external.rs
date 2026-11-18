//! O que o `trama` mostra do conteúdo externo do Claude Agent (H06): o texto das mensagens do
//! agente no stdout conforme chega, e o pensamento, as tool calls e os avisos em linhas curtas no
//! stderr.

use std::collections::{BTreeMap, BTreeSet};

use trama_core::external::{
    ExternalContent, ExternalEvent, MessageKind, Notice, Patch, ToolCallPatch,
};

/// Como um evento externo aparece.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// Texto da resposta, para o stdout. `separate` diz se ele abre uma mensagem do agente depois
    /// de outra, que fica num parágrafo próprio.
    Text { text: String, separate: bool },
    /// Uma linha curta para o stderr.
    Note(String),
}

/// O que já apareceu do conteúdo externo do turno.
#[derive(Debug)]
pub struct External {
    /// O texto mais recente de cada mensagem do agente.
    messages: BTreeMap<String, String>,
    /// Os pensamentos já avisados.
    thoughts: BTreeSet<String>,
    /// As tool calls já anunciadas.
    tools: BTreeSet<String>,
}

impl External {
    pub const fn new() -> Self {
        Self {
            messages: BTreeMap::new(),
            thoughts: BTreeSet::new(),
            tools: BTreeSet::new(),
        }
    }

    /// O que o evento mostra, se mostra algo.
    pub fn show(&mut self, event: &ExternalEvent) -> Option<Shown> {
        match event {
            ExternalEvent::MessageChunk {
                kind,
                message_id,
                content,
            } => self.message(*kind, message_id, std::slice::from_ref(content), true),
            ExternalEvent::Message {
                kind,
                message_id,
                content,
            } => self.message(*kind, message_id, content, false),
            ExternalEvent::ToolCall(patch) => self.tool(patch),
            ExternalEvent::Notice(notice) => Some(Shown::Note(notice_line(notice))),
            _ => None,
        }
    }

    /// Um pedaço ou uma mensagem inteira, sem repetir o prefixo já mostrado.
    fn message(
        &mut self,
        kind: MessageKind,
        message_id: &str,
        content: &[ExternalContent],
        chunk: bool,
    ) -> Option<Shown> {
        match kind {
            MessageKind::Agent => self.agent_message(message_id, texts(content), chunk),
            MessageKind::Thought => self
                .thoughts
                .insert(message_id.to_owned())
                .then(|| Shown::Note("pensando…".to_owned())),
            MessageKind::User => None,
        }
    }

    fn agent_message(&mut self, id: &str, text: String, chunk: bool) -> Option<Shown> {
        let first = self.messages.is_empty();
        if text.is_empty() && !self.messages.contains_key(id) {
            return None;
        }
        let previous = self.messages.entry(id.to_owned()).or_default();
        let mut separate = previous.is_empty() && !first;
        let shown = if chunk {
            previous.push_str(&text);
            text
        } else {
            // stdout pode ser um pipe: uma substituição que muda o prefixo abre outro parágrafo.
            let suffix = text.strip_prefix(previous.as_str());
            separate |= suffix.is_none() && !first;
            let shown = suffix.unwrap_or(&text).to_owned();
            *previous = text;
            shown
        };
        (!shown.is_empty()).then_some(Shown::Text {
            text: shown,
            separate,
        })
    }

    /// A primeira vez que uma tool call aparece com título.
    fn tool(&mut self, patch: &ToolCallPatch) -> Option<Shown> {
        let Patch::Set(title) = &patch.title else {
            return None;
        };
        self.tools
            .insert(patch.tool_call_id.as_str().to_owned())
            .then(|| Shown::Note(title.clone()))
    }
}

fn texts(content: &[ExternalContent]) -> String {
    content
        .iter()
        .filter_map(|content| match content {
            ExternalContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn notice_line(notice: &Notice) -> String {
    match &notice.description {
        Some(description) => format!("{}: {description}", notice.title),
        None => notice.title.clone(),
    }
}

#[cfg(test)]
#[path = "external_tests.rs"]
mod tests;
