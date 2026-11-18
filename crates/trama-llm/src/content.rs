//! Os blocos da resposta, montados a partir dos eventos que o stream emite.

use std::collections::BTreeMap;

use trama_core::{ContentBlock, Reasoning, TokenUsage};

use crate::{Outcome, StreamEnd, StreamEvent};

/// O que já chegou de uma resposta: os blocos por índice e o último uso.
///
/// Os pedaços de raciocínio montam um [`Reasoning::Plain`], que o [`StreamEvent::ThinkingDone`]
/// troca pelo raciocínio com o dado do provider.
#[derive(Debug, Default)]
pub(crate) struct Partial {
    blocks: BTreeMap<usize, ContentBlock>,
    usage: Option<TokenUsage>,
}

impl Partial {
    /// Junta um evento ao que já chegou.
    pub(crate) fn apply(&mut self, event: &StreamEvent) {
        match event {
            StreamEvent::Text { index, text } => {
                let block = self
                    .blocks
                    .entry(*index)
                    .or_insert_with(|| ContentBlock::Text {
                        text: String::new(),
                    });
                if let ContentBlock::Text { text: whole } = block {
                    whole.push_str(text);
                }
            }
            StreamEvent::Thinking { index, text } => {
                let block = self.blocks.entry(*index).or_insert_with(|| {
                    ContentBlock::Thinking(Reasoning::Plain {
                        thinking: String::new(),
                    })
                });
                if let ContentBlock::Thinking(Reasoning::Plain { thinking }) = block {
                    thinking.push_str(text);
                }
            }
            StreamEvent::ThinkingDone { index, reasoning } => {
                self.blocks
                    .insert(*index, ContentBlock::Thinking(reasoning.clone()));
            }
            StreamEvent::Usage(usage) => self.usage = Some(*usage),
            StreamEvent::MessageStart { .. }
            | StreamEvent::Retrying { .. }
            | StreamEvent::End(_) => {}
        }
    }

    /// O fim do stream com o que chegou.
    pub(crate) fn finish(self, outcome: Outcome) -> StreamEnd {
        StreamEnd {
            outcome,
            content: self.blocks.into_values().collect(),
            usage: self.usage,
        }
    }
}
