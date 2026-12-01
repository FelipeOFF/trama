//! Uma thread do motor do Delta como uma thread do Trama (#192).
//!
//! Os segmentos do `thread data`, na ordem do `buffer`, viram os turnos, com a mensagem da pessoa
//! e o conteúdo externo do agente montado pelos mesmos eventos de um agente ACP
//! (`external::apply`).
//!
//! O texto de cada segmento sai do `buffer` pelas âncoras já resolvidas: a mensagem da pessoa vai
//! da âncora até o fim do `enclosure`, o thinking do fim do título até o fim do conteúdo, e o
//! texto do agente é o que fica entre os segmentos, fora das faixas que as tools e os avisos
//! reservam. O Delta separa os blocos com `"\n\n"`, que sai nas pontas de cada texto.

use std::collections::BTreeMap;

use serde_json::Value;
use trama_core::external::{
    self, ExternalContent, ExternalEvent, MessageKind, Patch, ToolCallPatch, ToolCallStatus,
};
use trama_core::{ContentBlock, ModelRef, Role, StopReason, Timestamp, TurnState};
use trama_db::{ImportedSegment, ImportedTurn};

use super::formats::{
    AssistantTurnSegment, Segment, SegmentValue, ThinkingSegment, ThreadData, ToolUseSegment,
};

/// O provider de um turno cujo modelo o Delta não guardou.
pub const UNKNOWN_PROVIDER: &str = "delta";
/// O modelo de um turno cujo modelo o Delta não guardou.
pub const UNKNOWN_MODEL: &str = "unknown";

/// Os turnos de uma thread e as variantes de segmento que ainda não entram, com a contagem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Converted {
    pub turns: Vec<ImportedTurn>,
    pub left_out: BTreeMap<String, usize>,
}

/// As variantes que viram conteúdo no Trama.
pub const SUPPORTED: [&str; 4] = ["User", "AssistantTurn", "Thinking", "ToolUse"];

/// Os turnos da thread começam com a mensagem da pessoa, ou com uma resposta autônoma.
///
/// O que vem antes da primeira mensagem da pessoa forma um turno sem ela. Um segmento sem horário
/// fica com o do segmento anterior, e o primeiro, com `start`.
pub fn turns(data: &ThreadData, start: Timestamp) -> Converted {
    let mut segments: Vec<(u64, &Segment)> = Vec::with_capacity(data.messages.len());
    let mut left_out = BTreeMap::new();
    for segment in &data.messages {
        let variant = segment.value.variant();
        if !SUPPORTED.contains(&variant) {
            *left_out.entry(variant.to_owned()).or_insert(0) += 1;
        }
        let offset = segment
            .key
            .resolved_offset
            .or_else(|| segment.value.start());
        if let Some(offset) = offset {
            segments.push((offset, segment));
        }
    }
    segments.sort_by_key(|(offset, _)| *offset);
    let mut builder = Builder {
        data,
        time: start,
        turns: Vec::new(),
        current: None,
        left_out,
    };
    let mut cursor = 0;
    let mut previous: Option<String> = None;
    for (offset, segment) in segments {
        let start = segment
            .value
            .start()
            .map_or(offset, |start| start.min(offset));
        if let Some(key) = &previous {
            builder.prose(key, slice(&data.buffer, cursor, start));
        }
        let key = key(offset, segment);
        builder.segment(offset.max(cursor), key.clone(), segment);
        cursor = cursor
            .max(offset)
            .max(segment.value.end().unwrap_or(offset));
        previous = Some(key);
    }
    if let Some(key) = previous {
        builder.prose(&key, slice(&data.buffer, cursor, data.buffer.len() as u64));
    }
    builder.finish()
}

/// A faixa de bytes `[from, to)` do `buffer`.
fn slice(buffer: &str, from: u64, to: u64) -> &str {
    let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) else {
        return "";
    };
    buffer.get(from..to).unwrap_or_default()
}

/// O turno em montagem.
struct Turn {
    model: Option<ModelRef>,
    started_at: Timestamp,
    finished_at: Timestamp,
    answered: Option<bool>,
    segments: Vec<ImportedSegment>,
}

struct Builder<'a> {
    data: &'a ThreadData,
    time: Timestamp,
    turns: Vec<ImportedTurn>,
    current: Option<Turn>,
    left_out: BTreeMap<String, usize>,
}

impl Builder<'_> {
    fn segment(&mut self, offset: u64, key: String, segment: &Segment) {
        match &segment.value {
            SegmentValue::User(user) => {
                self.close();
                self.time = user.created_at.map_or(self.time, Timestamp::from_millis);
                let end = segment.value.end().unwrap_or(offset);
                let text = slice(&self.data.buffer, offset, end);
                let content = if text.is_empty() {
                    Vec::new()
                } else {
                    vec![ContentBlock::Text {
                        text: text.to_owned(),
                    }]
                };
                self.push(key, Role::User, content);
            }
            SegmentValue::AssistantTurn(turn) => self.assistant_turn(key, turn),
            SegmentValue::Thinking(thinking) => {
                let content = self.thinking(offset, &key, thinking);
                self.push(key, Role::Assistant, content);
            }
            SegmentValue::ToolUse(tool) => {
                self.push(key.clone(), Role::Assistant, tool_call(key, tool));
            }
            _ => {}
        }
    }

    /// O texto do agente depois do segmento, até o seguinte.
    fn prose(&mut self, key: &str, text: &str) {
        let text = text.strip_prefix("\n\n").unwrap_or(text);
        let text = text.strip_suffix("\n\n").unwrap_or(text);
        if text.trim().is_empty() {
            return;
        }
        let key = format!("{key}#text");
        let content = blocks(ExternalEvent::Message {
            kind: MessageKind::Agent,
            message_id: key.clone(),
            content: vec![ExternalContent::Text {
                text: text.to_owned(),
            }],
        });
        self.push(key, Role::Assistant, content);
    }

    fn assistant_turn(&mut self, key: String, turn: &AssistantTurnSegment) {
        if self
            .current
            .as_ref()
            .is_some_and(|turn| turn.answered.is_some())
        {
            self.close();
        }
        self.time = turn.created_at.map_or(self.time, Timestamp::from_millis);
        let model = self.actor_model(turn);
        let completed = turn.completed_at.map(Timestamp::from_millis);
        let current = self.current();
        current.model = model;
        current.answered = Some(completed.is_some());
        if let Some(completed) = completed {
            current.finished_at = current.finished_at.max(completed);
        }
        self.push(key, Role::Assistant, Vec::new());
    }

    /// O modelo do ator do turno, quando o Delta o guardou.
    fn actor_model(&self, turn: &AssistantTurnSegment) -> Option<ModelRef> {
        let actor = turn.agent_actor_id.as_ref()?;
        self.data
            .agent_actors
            .iter()
            .find(|entry| entry.key == *actor)
            .and_then(|entry| entry.value.model.clone())
            .filter(|model| !model.provider.is_empty() && !model.model.is_empty())
            .map(|model| ModelRef::new(model.provider, model.model))
    }

    fn thinking(&self, start: u64, key: &str, thinking: &ThinkingSegment) -> Vec<ContentBlock> {
        let offset = |anchor: &Option<super::formats::Anchor>| {
            anchor.as_ref().and_then(|anchor| anchor.resolved_offset)
        };
        let (Some(from), Some(to)) = (offset(&thinking.title_end), offset(&thinking.content_end))
        else {
            return Vec::new();
        };
        let text = slice(&self.data.buffer, from.max(start), to);
        if text.is_empty() {
            return Vec::new();
        }
        blocks(ExternalEvent::Message {
            kind: MessageKind::Thought,
            message_id: key.to_owned(),
            content: vec![ExternalContent::Text {
                text: text.to_owned(),
            }],
        })
    }

    fn current(&mut self) -> &mut Turn {
        let time = self.time;
        self.current.get_or_insert_with(|| Turn {
            model: None,
            started_at: time,
            finished_at: time,
            answered: None,
            segments: Vec::new(),
        })
    }

    fn push(&mut self, key: String, role: Role, content: Vec<ContentBlock>) {
        let time = self.time;
        let current = self.current();
        current.finished_at = current.finished_at.max(time);
        current.segments.push(ImportedSegment {
            key,
            role,
            content,
            created_at: time,
        });
    }

    /// Fecha o turno em montagem: concluído quando o Delta marcou o fim da resposta, e
    /// cancelado quando ela não terminou ou não começou.
    fn close(&mut self) {
        let Some(turn) = self.current.take() else {
            return;
        };
        let state = if turn.answered == Some(true) {
            TurnState::Completed {
                stop: StopReason::EndTurn,
            }
        } else {
            TurnState::Cancelled
        };
        let model = turn
            .model
            .or_else(|| {
                self.data
                    .model()
                    .filter(|model| !model.provider.is_empty() && !model.model.is_empty())
                    .map(|model| ModelRef::new(model.provider, model.model))
            })
            .unwrap_or_else(|| ModelRef::new(UNKNOWN_PROVIDER, UNKNOWN_MODEL));
        self.turns.push(ImportedTurn {
            model,
            state,
            started_at: turn.started_at,
            finished_at: turn.finished_at,
            segments: turn.segments,
        });
    }

    fn finish(mut self) -> Converted {
        self.close();
        Converted {
            turns: self.turns,
            left_out: self.left_out,
        }
    }
}

/// A chave do segmento, que não muda entre exportações: a variante e o lugar da âncora no CRDT,
/// ou o deslocamento quando o Delta não o deu.
fn key(offset: u64, segment: &Segment) -> String {
    let place = segment
        .key
        .stable_key()
        .unwrap_or_else(|| format!("@{offset}"));
    format!("{}:{place}", segment.value.variant())
}

/// Os blocos de um evento aplicado sozinho.
fn blocks(event: ExternalEvent) -> Vec<ContentBlock> {
    let mut blocks = Vec::new();
    external::apply(&mut blocks, event);
    blocks
}

/// O card de uma tool call, com o input, a saída e o status do Delta.
fn tool_call(key: String, tool: &ToolUseSegment) -> Vec<ContentBlock> {
    let id = if tool.id.is_empty() {
        key
    } else {
        tool.id.clone()
    };
    let mut patch = ToolCallPatch::new(id);
    if !tool.name.is_empty() {
        patch.name = Patch::Set(tool.name.clone());
        patch.title = Patch::Set(tool.name.clone());
    }
    patch.status = Patch::Set(match tool.status.as_ref().map(|tag| tag.0.as_str()) {
        Some("Succeeded") => ToolCallStatus::Completed,
        Some("Failed") => ToolCallStatus::Failed,
        _ => ToolCallStatus::Cancelled,
    });
    if !tool.input.trim().is_empty() {
        let input =
            serde_json::from_str(&tool.input).unwrap_or_else(|_| Value::String(tool.input.clone()));
        patch.raw_input = Patch::Set(input);
    }
    if let Some(output) = &tool.output {
        patch.raw_output = Patch::Set(Value::String(output.clone()));
    }
    blocks(ExternalEvent::ToolCall(patch))
}
