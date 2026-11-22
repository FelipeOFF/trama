//! A redaction do stream do provider (J17): o texto e o raciocínio em texto de cada bloco passam
//! pelo redator incremental antes do evento ao consumidor e da resposta gravada. Um segredo
//! partido entre dois deltas sai como um marcador só.
//!
//! O redator de um bloco fecha quando outro bloco começa e no fim do stream; no cancelamento e na
//! falha, o começo de um valor que ficou preso vira o marcador dele. O raciocínio assinado ou
//! cifrado, que chega inteiro no fim do bloco, passa como veio: o provider recusa um raciocínio
//! mudado.

use std::collections::BTreeMap;

use trama_core::redaction::Stream;
use trama_core::{ContentBlock, Reasoning, Redactions};
use trama_llm::{Outcome, StreamEvent};

/// O que um bloco de texto do stream é.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Text,
    Thinking,
}

/// Os redatores dos blocos abertos de uma tentativa.
#[derive(Debug)]
pub struct StreamRedaction {
    redactions: Redactions,
    open: BTreeMap<(usize, Kind), Stream>,
}

impl StreamRedaction {
    pub const fn new(redactions: Redactions) -> Self {
        Self {
            redactions,
            open: BTreeMap::new(),
        }
    }

    /// Os eventos que saem no lugar de `event`: o texto redigido do bloco e, antes dele, o que os
    /// outros blocos seguravam quando ele os fecha.
    pub fn apply(&mut self, event: StreamEvent) -> Vec<StreamEvent> {
        match event {
            StreamEvent::Text { index, text } => self.piece(index, Kind::Text, &text),
            StreamEvent::Thinking { index, text } => self.piece(index, Kind::Thinking, &text),
            StreamEvent::Retrying { .. } => {
                // A tentativa nova descarta os blocos da anterior, com o que eles seguravam.
                self.open.clear();
                vec![event]
            }
            StreamEvent::End(ref end) => {
                let aborted = !matches!(end.outcome, Outcome::Completed { .. });
                let mut events = self.close(|_| true, aborted);
                events.push(event);
                events
            }
            StreamEvent::MessageStart { .. } | StreamEvent::Usage(_) => vec![event],
            other => {
                let mut events = self.close(|_| true, false);
                events.push(other);
                events
            }
        }
    }

    fn piece(&mut self, index: usize, kind: Kind, text: &str) -> Vec<StreamEvent> {
        let mut events = self.close(|key| key != (index, kind), false);
        let redactions = &self.redactions;
        let out = self
            .open
            .entry((index, kind))
            .or_insert_with(|| redactions.stream())
            .push(text);
        events.extend(event(index, kind, out));
        events
    }

    /// Fecha os blocos que `which` escolhe, soltando o que cada um segurava.
    fn close(&mut self, which: impl Fn((usize, Kind)) -> bool, aborted: bool) -> Vec<StreamEvent> {
        let keys: Vec<_> = self
            .open
            .keys()
            .copied()
            .filter(|key| which(*key))
            .collect();
        keys.into_iter()
            .filter_map(|key| {
                let mut stream = self.open.remove(&key)?;
                let rest = if aborted {
                    stream.abort()
                } else {
                    stream.finish()
                };
                event(key.0, key.1, rest)
            })
            .collect()
    }
}

fn event(index: usize, kind: Kind, text: String) -> Option<StreamEvent> {
    if text.is_empty() {
        return None;
    }
    Some(match kind {
        Kind::Text => StreamEvent::Text { index, text },
        Kind::Thinking => StreamEvent::Thinking { index, text },
    })
}

/// O parcial de uma resposta que parou no meio, com o texto e o raciocínio sem assinatura
/// redigidos como o redator incremental os soltaria no cancelamento: sem o prefixo de um valor
/// no fim.
pub fn partial(redactions: &Redactions, content: Vec<ContentBlock>) -> Vec<ContentBlock> {
    content
        .into_iter()
        .map(|block| match block {
            ContentBlock::Text { text } => ContentBlock::Text {
                text: redactions.partial(&text),
            },
            ContentBlock::Thinking(Reasoning::Plain { thinking }) => {
                ContentBlock::Thinking(Reasoning::Plain {
                    thinking: redactions.partial(&thinking),
                })
            }
            other => other,
        })
        .collect()
}

#[cfg(test)]
#[path = "stream_redaction_tests.rs"]
mod tests;
