//! A resposta que está chegando, montada dos eventos do stream para ser gravada aos lotes.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};
use trama_core::{ContentBlock, Reasoning};
use trama_llm::StreamEvent;

/// Os blocos que chegaram da tentativa em curso, por índice, e se mudaram desde a última
/// gravação.
#[derive(Debug, Default)]
pub struct Draft {
    blocks: BTreeMap<usize, ContentBlock>,
    /// Os blocos que terminaram: o raciocínio com o dado do provider e as tool calls com o input
    /// completo.
    finished: BTreeSet<usize>,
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
                self.finish(*index, ContentBlock::Thinking(reasoning.clone()));
                (*index, true)
            }
            StreamEvent::ToolUseStart { index, id, name } => {
                self.blocks
                    .insert(*index, tool_use(id, name, Value::Object(Map::new())));
                (*index, false)
            }
            StreamEvent::ToolUseInput { index, input } => {
                if let Some(ContentBlock::ToolUse { input: whole, .. }) = self.blocks.get_mut(index)
                {
                    whole.clone_from(input);
                }
                (*index, false)
            }
            StreamEvent::ToolUseDone {
                index,
                id,
                name,
                input,
            } => {
                self.finish(*index, tool_use(id, name, input.clone()));
                (*index, true)
            }
            StreamEvent::MessageStart { .. }
            | StreamEvent::Compacted { .. }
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
        self.finished.clear();
        self.current = None;
        self.changed = true;
    }

    /// O que fica de uma tentativa que falhou depois de pedir tools (H14): as tool calls com o
    /// input completo e o raciocínio terminado que as precede, que a API exige de volta junto
    /// delas. O texto e os blocos que não terminaram saem.
    pub fn finished_blocks(&self) -> Vec<ContentBlock> {
        self.finished
            .iter()
            .filter_map(|index| self.blocks.get(index).cloned())
            .collect()
    }

    pub fn prefix_len(&self, index: usize) -> usize {
        self.blocks.range(..index).count()
    }

    /// Os blocos, em ordem, se mudaram desde a última vez que foram pedidos.
    pub fn take_changes(&mut self) -> Option<Vec<ContentBlock>> {
        std::mem::take(&mut self.changed).then(|| self.blocks.values().cloned().collect())
    }

    fn finish(&mut self, index: usize, block: ContentBlock) {
        self.blocks.insert(index, block);
        self.finished.insert(index);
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

fn tool_use(id: &str, name: &str, input: Value) -> ContentBlock {
    ContentBlock::ToolUse {
        id: id.to_owned(),
        name: name.to_owned(),
        input,
    }
}
