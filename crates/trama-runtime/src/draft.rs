//! A resposta que está chegando, montada dos eventos do stream para ser gravada aos lotes.

use std::collections::BTreeMap;

use trama_core::{ContentBlock, Reasoning};
use trama_llm::StreamEvent;

/// Os blocos que chegaram da tentativa em curso, por índice, e se mudaram desde a última
/// gravação.
#[derive(Debug, Default)]
pub struct Draft {
    blocks: BTreeMap<usize, ContentBlock>,
    /// O bloco que recebeu o último pedaço; um pedaço de outro bloco fecha este.
    current: Option<usize>,
    changed: bool,
}

impl Draft {
    /// Junta o evento à resposta e diz se ele fechou um bloco, que é gravado na hora (H20).
    pub fn apply(&mut self, event: &StreamEvent) -> bool {
        let (index, closes) = match event {
            StreamEvent::Text { index, text } => {
                self.append_text(*index, text);
                (*index, false)
            }
            StreamEvent::Thinking { index, text } => {
                self.append_thinking(*index, text);
                (*index, false)
            }
            StreamEvent::ThinkingDone { index, reasoning } => {
                self.blocks
                    .insert(*index, ContentBlock::Thinking(reasoning.clone()));
                (*index, true)
            }
            // As tool calls entram com as rodadas (H04); até lá, o request não tem tools.
            StreamEvent::ToolUseStart { .. }
            | StreamEvent::ToolUseInput { .. }
            | StreamEvent::ToolUseDone { .. }
            | StreamEvent::MessageStart { .. }
            | StreamEvent::Usage(_)
            | StreamEvent::Retrying { .. }
            | StreamEvent::End(_) => return false,
        };
        self.changed = true;
        let previous = self.current.replace(index);
        if closes {
            self.current = None;
        }
        closes || previous.is_some_and(|previous| previous != index)
    }

    /// Descarta a tentativa que falhou: a resposta da próxima a substitui (F21).
    pub fn discard(&mut self) {
        self.blocks.clear();
        self.current = None;
        self.changed = true;
    }

    /// Os blocos, em ordem, se mudaram desde a última vez que foram pedidos.
    pub fn take_changes(&mut self) -> Option<Vec<ContentBlock>> {
        std::mem::take(&mut self.changed).then(|| self.blocks.values().cloned().collect())
    }

    fn append_text(&mut self, index: usize, piece: &str) {
        let block = self
            .blocks
            .entry(index)
            .or_insert_with(|| ContentBlock::Text {
                text: String::new(),
            });
        if let ContentBlock::Text { text } = block {
            text.push_str(piece);
        }
    }

    fn append_thinking(&mut self, index: usize, piece: &str) {
        let block = self.blocks.entry(index).or_insert_with(|| {
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: String::new(),
            })
        });
        if let ContentBlock::Thinking(Reasoning::Plain { thinking }) = block {
            thinking.push_str(piece);
        }
    }
}
