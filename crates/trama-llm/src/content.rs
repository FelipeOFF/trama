//! Os blocos da resposta, montados a partir dos eventos que o stream emite.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use trama_core::{ContentBlock, Reasoning, TokenUsage};

use crate::{Outcome, StreamEnd, StreamEvent};

/// O que já chegou de uma resposta: os blocos por índice e o uso do turno.
///
/// Os pedaços de raciocínio montam um [`Reasoning::Plain`], que o [`StreamEvent::ThinkingDone`]
/// troca pelo raciocínio com o dado do provider. Uma tool use aberta fica com o último input
/// parcial, para o fim cancelado listar a chamada.
///
/// O uso soma o das tentativas descartadas ao último que a tentativa em curso informou (F32), e
/// cada tentativa medida fica com o seu.
#[derive(Debug, Default)]
pub struct Partial {
    blocks: BTreeMap<usize, ContentBlock>,
    /// O último uso que a tentativa em curso informou, só dela.
    current: Option<TokenUsage>,
    /// O uso de cada tentativa descartada que o provider mediu.
    discarded: Vec<TokenUsage>,
}

impl Partial {
    /// Junta um evento ao que já chegou e devolve o evento para quem consome: o uso sai somado ao
    /// das tentativas descartadas.
    pub(crate) fn apply(&mut self, event: StreamEvent) -> StreamEvent {
        if let StreamEvent::Usage(usage) = event {
            self.current = Some(usage);
            return StreamEvent::Usage(
                self.discarded
                    .iter()
                    .fold(usage, |sum, attempt| attempt.plus(sum)),
            );
        }
        self.add(&event);
        event
    }

    /// Descarta a tentativa que falhou: os blocos dela saem, e o uso dela continua no do turno
    /// (F21, F32). Devolve o uso que o provider informou nela.
    pub(crate) fn discard(&mut self) -> Option<TokenUsage> {
        self.blocks.clear();
        let usage = self.current.take();
        self.discarded.extend(usage);
        usage
    }

    fn add(&mut self, event: &StreamEvent) {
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
            StreamEvent::ToolUseStart { index, id, name } => {
                let block = ContentBlock::ToolUse {
                    id: id.clone(),
                    name: name.clone(),
                    input: Value::Object(Map::new()),
                };
                self.blocks.insert(*index, block);
            }
            StreamEvent::ToolUseInput { index, input } => {
                if let Some(ContentBlock::ToolUse { input: whole, .. }) = self.blocks.get_mut(index)
                {
                    whole.clone_from(input);
                }
            }
            StreamEvent::ToolUseDone {
                index,
                id,
                name,
                input,
            } => {
                let block = ContentBlock::ToolUse {
                    id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                };
                self.blocks.insert(*index, block);
            }
            StreamEvent::MessageStart { .. }
            | StreamEvent::Compacted { .. }
            | StreamEvent::Usage(_)
            | StreamEvent::Retrying { .. }
            | StreamEvent::End(_) => {}
        }
    }

    /// O fim do stream com o que chegou.
    pub(crate) fn finish(self, outcome: Outcome) -> StreamEnd {
        let mut attempts = self.discarded;
        attempts.extend(self.current);
        StreamEnd {
            outcome,
            content: self.blocks.into_values().collect(),
            usage: attempts.iter().copied().reduce(TokenUsage::plus),
            attempts,
        }
    }
}
