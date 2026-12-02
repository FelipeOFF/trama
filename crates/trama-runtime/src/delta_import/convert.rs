//! Uma thread do Delta como uma thread do Trama (#192), do motor dele ou de um agente ACP (#194).
//!
//! Os segmentos do `thread data`, na ordem do `buffer`, viram os turnos, com a mensagem da pessoa
//! e o conteúdo externo do agente montado pelos mesmos eventos de um agente ACP
//! (`external::apply`).
//!
//! O texto de cada segmento sai do `buffer` pelas âncoras já resolvidas: a mensagem da pessoa vai
//! da âncora até o fim do `enclosure`, o thinking do fim do título até o fim do conteúdo, e o
//! texto do agente é o que fica entre os segmentos, fora das faixas que as tools e os avisos
//! reservam. O Delta separa os blocos com `"\n\n"`, que sai nas pontas de cada texto.
//!
//! As imagens e os comentários (#193) juntam-se às mensagens dos segmentos depois deles
//! ([`ImportedAddition`]): a referência `![…](delta-img://…)` no texto da pessoa vira a imagem, com
//! os bytes lidos da cópia do banco, e os comentários entram na mensagem da pessoa que os entregou
//! ([`super::comments`]).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use trama_core::comment::{reply_omissions, without_replies};
use trama_core::external::{
    self, ExternalContent, ExternalEvent, MessageKind, Patch, ToolCallPatch, ToolCallStatus,
    ToolKind,
};
use trama_core::{ContentBlock, ImageBlock, ModelRef, Role, StopReason, Timestamp, TurnState};
use trama_db::{ImportedAddition, ImportedSegment, ImportedTurn};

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
    /// As imagens e os comentários que se juntam às mensagens.
    pub additions: Vec<ImportedAddition>,
    /// Os bytes de cada imagem que entra, para os assets da thread.
    pub assets: Vec<(ImageBlock, Vec<u8>)>,
    /// As imagens que ficam de fora, pelo motivo, e os comentários que ficam de fora.
    pub images_left: ImagesLeft,
    pub comments_left: usize,
}

/// As imagens de uma thread que ficam de fora, pelo motivo (#194).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImagesLeft {
    /// Sem os bytes na tabela `local_history_blobs` da cópia do banco (L125).
    pub missing: usize,
    /// De um tipo que o Trama não guarda como imagem.
    pub unsupported: usize,
    /// Citadas fora de uma mensagem da pessoa: quantas em cada variante de segmento do Delta.
    pub outside: BTreeMap<String, usize>,
    /// Sem referência no transcript.
    pub unreferenced: usize,
    /// As que o Trama não conseguiu gravar como asset da thread.
    pub unwritten: usize,
}

impl ImagesLeft {
    /// Quantas ficam de fora.
    pub fn total(&self) -> usize {
        self.missing
            + self.unsupported
            + self.outside.values().sum::<usize>()
            + self.unreferenced
            + self.unwritten
    }

    pub fn is_empty(&self) -> bool {
        self.total() == 0
    }

    /// Soma as de `other`.
    pub fn add(&mut self, other: &Self) {
        self.missing += other.missing;
        self.unsupported += other.unsupported;
        for (variant, count) in &other.outside {
            *self.outside.entry(variant.clone()).or_insert(0) += count;
        }
        self.unreferenced += other.unreferenced;
        self.unwritten += other.unwritten;
    }

    /// Cada motivo numa frase para a pessoa.
    pub fn describe(&self) -> Vec<String> {
        let mut parts = Vec::new();
        let mut push = |count: usize, why: String| {
            if count > 0 {
                parts.push(format!("{count} imagem(ns) {why}"));
            }
        };
        push(self.missing, "sem os bytes na cópia do banco".to_owned());
        push(self.unsupported, "de tipo sem suporte".to_owned());
        for (variant, count) in &self.outside {
            push(
                *count,
                format!("citada(s) fora de uma mensagem da pessoa, num segmento {variant}"),
            );
        }
        push(self.unreferenced, "sem referência no transcript".to_owned());
        push(self.unwritten, "que o Trama não gravou".to_owned());
        parts
    }

    /// Os motivos em JSON.
    pub fn json(&self) -> Value {
        serde_json::json!({
            "total": self.total(),
            "missing": self.missing,
            "unsupported": self.unsupported,
            "outside_user_message": self.outside,
            "unreferenced": self.unreferenced,
            "unwritten": self.unwritten,
        })
    }
}

/// O texto que um segmento pôs na mensagem e onde ele começa no `buffer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Span {
    pub key: String,
    pub role: Role,
    pub start: usize,
    pub text: String,
    prose: bool,
}

impl Span {
    /// Se o trecho `[from, to)` do `buffer` está no texto do segmento.
    pub(super) const fn holds(&self, from: usize, to: usize) -> bool {
        self.start <= from && to <= self.start + self.text.len()
    }

    pub(super) fn comment_text(
        &self,
        offset: usize,
        len: usize,
    ) -> Option<(std::borrow::Cow<'_, str>, usize)> {
        if !self.prose {
            return Some((std::borrow::Cow::Borrowed(&self.text), offset));
        }
        let mut removed = 0;
        for range in reply_omissions(&self.text) {
            if range.start >= offset + len {
                break;
            }
            if range.end > offset {
                return None;
            }
            removed += range.len();
        }
        let offset = offset - removed;
        let text = without_replies(&self.text);
        (offset + len <= text.len()).then_some((std::borrow::Cow::Owned(text), offset))
    }
}

/// A thread inteira: os turnos e as imagens e os comentários, com os bytes das imagens por `oid`.
pub fn thread(data: &ThreadData, start: Timestamp, blobs: &BTreeMap<String, Vec<u8>>) -> Converted {
    let deliveries = super::comments::deliveries(data);
    let (mut converted, spans) = build(data, start, deliveries.values().copied().collect());
    images(data, &spans, blobs, &mut converted);
    let comments = super::comments::additions(data, &spans, &deliveries);
    converted.additions.extend(comments.additions);
    converted.comments_left = comments.left_out;
    converted
}

/// Cada imagem referenciada no texto de uma mensagem da pessoa, com os bytes na cópia, vira um
/// anexo dela; as outras ficam de fora.
fn images(
    data: &ThreadData,
    spans: &[Span],
    blobs: &BTreeMap<String, Vec<u8>>,
    converted: &mut Converted,
) {
    for (url, oid) in data.image_blobs() {
        let Some(bytes) = blobs.get(&oid) else {
            converted.images_left.missing += 1;
            continue;
        };
        let block = crate::assets::image_type(bytes)
            .and_then(|kind| crate::assets::image_block(bytes, kind));
        let Some(image) = block else {
            converted.images_left.unsupported += 1;
            continue;
        };
        let previous = converted.additions.len();
        for span in spans.iter().filter(|span| span.role == Role::User) {
            for (index, reference) in image_references(&span.text, &url).into_iter().enumerate() {
                let mut key = format!("{}#image:{url}", span.key);
                if index > 0 {
                    use std::fmt::Write as _;
                    let _ = write!(key, "#{index}");
                }
                converted.additions.push(ImportedAddition::Image {
                    key,
                    segment: span.key.clone(),
                    reference: reference.to_owned(),
                    image: image.clone(),
                });
            }
        }
        if previous == converted.additions.len() {
            match reference_variant(data, &url) {
                Some(variant) => {
                    *converted.images_left.outside.entry(variant).or_insert(0) += 1;
                }
                None => converted.images_left.unreferenced += 1,
            }
        } else {
            converted.assets.push((image, bytes.clone()));
        }
    }
}

/// A variante do segmento em cujo texto o `buffer` cita a imagem fora de uma mensagem da pessoa:
/// o segmento cuja faixa tem a citação, ou `AssistantTurn` no texto do agente entre os segmentos.
/// `None` quando o `buffer` não cita a imagem.
fn reference_variant(data: &ThreadData, url: &str) -> Option<String> {
    let at = data.buffer.find(url)? as u64;
    let variant = data
        .messages
        .iter()
        .find(|segment| {
            let start = segment.value.start().or(segment.key.resolved_offset);
            matches!((start, segment.value.end()), (Some(start), Some(end)) if start <= at && at < end)
        })
        .map_or("AssistantTurn", |segment| segment.value.variant());
    Some(variant.to_owned())
}

/// A referência markdown `![…](url)` à imagem no texto.
fn image_references<'a>(text: &'a str, url: &str) -> Vec<&'a str> {
    let target = format!("]({url})");
    text.match_indices(&target)
        .filter_map(|(close, _)| {
            let open = text[..close].rfind("![")?;
            let alt = &text[open + 2..close];
            (!alt.contains(['[', ']', '\n'])).then(|| &text[open..close + target.len()])
        })
        .collect()
}

/// As variantes que viram conteúdo no Trama.
pub const SUPPORTED: [&str; 4] = ["User", "AssistantTurn", "Thinking", "ToolUse"];

/// Os turnos da thread começam com a mensagem da pessoa, ou com uma resposta autônoma.
///
/// O que vem antes da primeira mensagem da pessoa forma um turno sem ela. Um segmento sem horário
/// fica com o do segmento anterior, e o primeiro, com `start`.
pub fn turns(data: &ThreadData, start: Timestamp) -> Converted {
    thread(data, start, &BTreeMap::new())
}

fn build(
    data: &ThreadData,
    start: Timestamp,
    deliveries: BTreeSet<usize>,
) -> (Converted, Vec<Span>) {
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
        spans: Vec::new(),
        deliveries,
    };
    let mut cursor = 0;
    let mut previous: Option<String> = None;
    for (offset, segment) in segments {
        let start = segment
            .value
            .start()
            .map_or(offset, |start| start.min(offset));
        if let Some(key) = &previous {
            builder.prose(key, cursor, slice(&data.buffer, cursor, start));
        }
        let key = key(offset, segment);
        builder.segment(offset.max(cursor), key.clone(), segment);
        cursor = cursor
            .max(offset)
            .max(segment.value.end().unwrap_or(offset));
        previous = Some(key);
    }
    if let Some(key) = previous {
        builder.prose(
            &key,
            cursor,
            slice(&data.buffer, cursor, data.buffer.len() as u64),
        );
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
    spans: Vec<Span>,
    deliveries: BTreeSet<usize>,
}

impl Builder<'_> {
    fn segment(&mut self, offset: u64, key: String, segment: &Segment) {
        match &segment.value {
            SegmentValue::User(user) => {
                self.close();
                self.time = user.created_at.map_or(self.time, Timestamp::from_millis);
                let end = segment.value.end().unwrap_or(offset);
                let text = slice(&self.data.buffer, offset, end);
                self.span(&key, Role::User, offset, text, false);
                let delivered_here =
                    usize::try_from(offset).is_ok_and(|at| self.deliveries.contains(&at));
                let content = if text.is_empty() && !delivered_here {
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
    fn prose(&mut self, key: &str, from: u64, text: &str) {
        let stripped = text.strip_prefix("\n\n").unwrap_or(text);
        let from = from + (text.len() - stripped.len()) as u64;
        let text = stripped.strip_suffix("\n\n").unwrap_or(stripped);
        if text.trim().is_empty() {
            return;
        }
        let key = format!("{key}#text");
        self.span(&key, Role::Assistant, from, text, true);
        let text = without_replies(text);
        if text.trim().is_empty() {
            return;
        }
        let content = blocks(ExternalEvent::Message {
            kind: MessageKind::Agent,
            message_id: key.clone(),
            content: vec![ExternalContent::Text { text }],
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

    /// Guarda o texto que o segmento pôs na mensagem, para os comentários acharem o trecho.
    fn span(&mut self, key: &str, role: Role, start: u64, text: &str, prose: bool) {
        if let Ok(start) = usize::try_from(start) {
            self.spans.push(Span {
                key: key.to_owned(),
                role,
                start,
                text: text.to_owned(),
                prose,
            });
        }
    }

    fn thinking(&mut self, start: u64, key: &str, thinking: &ThinkingSegment) -> Vec<ContentBlock> {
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
        self.span(key, Role::Assistant, from.max(start), text, false);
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

    fn finish(mut self) -> (Converted, Vec<Span>) {
        self.close();
        let converted = Converted {
            turns: self.turns,
            left_out: self.left_out,
            ..Converted::default()
        };
        (converted, self.spans)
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
    if let Some(title) = tool.acp_title() {
        patch.title = Patch::Set(title.to_owned());
    }
    if let Some(kind) = tool.acp_kind() {
        patch.kind = Patch::Set(tool_kind(kind));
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

/// O tipo ACP de uma tool call, pelo nome da variante do Delta ou do fio do ACP.
fn tool_kind(kind: &str) -> ToolKind {
    match kind.to_ascii_lowercase().replace('_', "").as_str() {
        "read" => ToolKind::Read,
        "edit" => ToolKind::Edit,
        "delete" => ToolKind::Delete,
        "move" => ToolKind::Move,
        "search" => ToolKind::Search,
        "execute" => ToolKind::Execute,
        "think" => ToolKind::Think,
        "fetch" => ToolKind::Fetch,
        "switchmode" => ToolKind::SwitchMode,
        _ => ToolKind::Other,
    }
}
