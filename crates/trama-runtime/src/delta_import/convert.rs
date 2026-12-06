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
//!
//! As mensagens entre agentes (#195) viram o que o Trama entrega nativamente: a `Completion` de um
//! subagente vira o `<subagent-completion>` da mãe, e a `Direct`, o `<agent-message>` do
//! `send_agent_message`, os dois como mensagem do lado da pessoa, com a thread do Trama de quem
//! mandou quando ela já entrou. A tool que abriu um subagente ganha a saída do `spawn_subthread`,
//! com a thread do Trama da filha, e o transcript da mãe mostra o card dela.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use trama_core::comment::{reply_omissions, without_replies};
use trama_core::external::{
    self, ExternalContent, ExternalEvent, MessageKind, Patch, ToolCallPatch, ToolCallStatus,
    ToolKind,
};
use trama_core::{ContentBlock, ImageBlock, ModelRef, Role, StopReason, Timestamp, TurnState};
use trama_db::{ImportedAddition, ImportedSegment, ImportedTurn};

use super::comments::CommentsLeft;
use super::formats::{
    AgentMessageSegment, AssistantTurnSegment, Harness, Segment, SegmentValue, ThinkingSegment,
    ThreadData, ToolUseSegment, acp_model_name,
};
use super::links::Relatives;
use crate::mention_links::THREAD_LINK;
use crate::subagents::SPAWN_SUBTHREAD;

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
    /// As imagens e os comentários que ficam de fora, pelo motivo.
    pub images_left: ImagesLeft,
    pub comments_left: CommentsLeft,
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
    prose: Option<Prose>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Prose {
    shown: String,
    replies: Vec<ReplyOmission>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReplyOmission {
    range: std::ops::Range<usize>,
    removed_before: usize,
}

impl Prose {
    fn with_replies(text: &str, shown: &str) -> Self {
        let mut removed = 0;
        let replies = reply_omissions(text)
            .map(|range| {
                let removed_before = removed;
                removed += range.len();
                ReplyOmission {
                    range,
                    removed_before,
                }
            })
            .collect();
        Self {
            shown: shown.to_owned(),
            replies,
        }
    }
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
    ) -> Result<(&str, usize), super::comments::Unplaced> {
        use super::comments::Unplaced;
        let Some(prose) = &self.prose else {
            return Ok((&self.text, offset));
        };
        let end = offset + len;
        let index = prose
            .replies
            .partition_point(|reply| reply.range.end <= offset);
        if let Some(reply) = prose.replies.get(index) {
            let range = &reply.range;
            if range.start < end {
                return Err(if range.start <= offset && end <= range.end {
                    Unplaced::InReply
                } else {
                    Unplaced::Unresolved
                });
            }
        }
        let removed = prose.replies[..index]
            .last()
            .map_or(0, |reply| reply.removed_before + reply.range.len());
        let offset = offset - removed;
        (offset + len <= prose.shown.len())
            .then_some((prose.shown.as_str(), offset))
            .ok_or(Unplaced::Unresolved)
    }
}

/// A thread inteira: os turnos e as imagens e os comentários, com os bytes das imagens por `oid`.
pub fn thread(data: &ThreadData, start: Timestamp, blobs: &BTreeMap<String, Vec<u8>>) -> Converted {
    thread_with_agent(data, start, blobs, None, Relatives::default())
}

/// A thread inteira entre as outras da exportação (#195): as mensagens entre agentes e as tools
/// de spawn apontam as threads do Trama das que já entraram.
pub fn thread_among(
    data: &ThreadData,
    start: Timestamp,
    blobs: &BTreeMap<String, Vec<u8>>,
    relatives: Relatives<'_>,
) -> Converted {
    thread_with_agent(data, start, blobs, None, relatives)
}

pub(super) fn thread_with_agent(
    data: &ThreadData,
    start: Timestamp,
    blobs: &BTreeMap<String, Vec<u8>>,
    agent: Option<&super::agents::AcpAgent>,
    relatives: Relatives<'_>,
) -> Converted {
    let deliveries = super::comments::deliveries(data);
    let (mut converted, spans) = build(
        data,
        start,
        deliveries.values().copied().collect(),
        agent,
        relatives,
    );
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
            for (index, range) in image_references(&span.text, &url).enumerate() {
                let mut key = format!("{}#image:{url}", span.key);
                if index > 0 {
                    use std::fmt::Write as _;
                    let _ = write!(key, "#{index}");
                }
                converted.additions.push(ImportedAddition::Image {
                    key,
                    segment: span.key.clone(),
                    reference: span.text[range].to_owned(),
                    image: image.clone(),
                });
            }
        }
        report_image_references(data, spans, &url, &mut converted.images_left);
        if previous != converted.additions.len() {
            converted.assets.push((image, bytes.clone()));
        }
    }
}

fn report_image_references(data: &ThreadData, spans: &[Span], url: &str, left: &mut ImagesLeft) {
    let mut references = image_references(&data.buffer, url).peekable();
    if references.peek().is_none() {
        left.unreferenced += 1;
        return;
    }
    for range in references {
        if !spans
            .iter()
            .any(|span| span.role == Role::User && span.holds(range.start, range.end))
        {
            let variant = reference_variant(data, range.start as u64);
            *left.outside.entry(variant.to_owned()).or_insert(0) += 1;
        }
    }
}

/// The enclosing segment, or assistant prose between segments.
fn reference_variant(data: &ThreadData, at: u64) -> &str {
    data
        .messages
        .iter()
        .find(|segment| {
            let start = segment.value.start().or(segment.key.resolved_offset);
            matches!((start, segment.value.end()), (Some(start), Some(end)) if start <= at && at < end)
        })
        .map_or("AssistantTurn", |segment| segment.value.variant())
}

/// A referência markdown `![…](url)` à imagem no texto.
fn image_references<'a>(
    text: &'a str,
    url: &str,
) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    let target = format!("]({url})");
    // Return offsets into the buffer, so reporting and attachment use the same Markdown match.
    text.match_indices("](").filter_map(move |(close, _)| {
        if !text[close..].starts_with(&target) {
            return None;
        }
        let open = text[..close].rfind("![")?;
        let alt = &text[open + 2..close];
        (!alt.contains(['[', ']', '\n'])).then_some(open..close + target.len())
    })
}

/// As variantes que viram conteúdo no Trama.
pub const SUPPORTED: [&str; 5] = [
    "User",
    "AssistantTurn",
    "Thinking",
    "ToolUse",
    "AgentMessage",
];

/// As tools com que o Delta abre um subagente: a subthread da 0.28 e o subagente anexado legado.
const SPAWN_TOOLS: [&str; 2] = ["spawn_subthread", "spawn_subagent"];

/// Por que os segmentos de uma variante ficam de fora, quando o import sabe dizer.
pub fn left_out_reason(variant: &str) -> Option<&'static str> {
    match variant {
        "AgentMessage" => {
            Some("mensagem entre agentes sem texto ou de um tipo sem equivalente no Trama")
        }
        "SessionMessage" => Some(
            "mensagem da sessão ACP com outra thread, que o Trama só troca com uma sessão viva do agente",
        ),
        _ => None,
    }
}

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
    agent: Option<&super::agents::AcpAgent>,
    relatives: Relatives<'_>,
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
        fallback_model: fallback_model(data, agent),
        time: start,
        turns: Vec::new(),
        current: None,
        left_out,
        spans: Vec::new(),
        deliveries,
        relatives,
        additions: Vec::new(),
    };
    let mut cursor = 0;
    let mut previous: Option<String> = None;
    for (index, &(offset, segment)) in segments.iter().enumerate() {
        let start = segment
            .value
            .start()
            .map_or(offset, |start| start.min(offset));
        if let Some(key) = &previous {
            builder.prose(key, cursor, slice(&data.buffer, cursor, start));
        }
        let key = key(offset, segment);
        // A message that the parent answers in a turn of its own opens that turn, as a report
        // that woke an idle parent; one in the middle of a turn joins it (L105).
        let opens_turn = segments
            .get(index + 1)
            .is_none_or(|(_, next)| matches!(next.value, SegmentValue::AssistantTurn(_)));
        builder.segment(offset.max(cursor), key.clone(), segment, opens_turn);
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

fn fallback_model(data: &ThreadData, agent: Option<&super::agents::AcpAgent>) -> ModelRef {
    if let Some(agent) = agent {
        return super::agents::model(agent, data.acp_model());
    }
    match data.harness() {
        Harness::Acp { .. } => ModelRef::new(UNKNOWN_PROVIDER, UNKNOWN_MODEL),
        Harness::Delta => data
            .model()
            .filter(|model| !model.provider.is_empty() && !model.model.is_empty())
            .map_or_else(
                || ModelRef::new(UNKNOWN_PROVIDER, UNKNOWN_MODEL),
                |model| ModelRef::new(model.provider, model.model),
            ),
    }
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
    fallback_model: ModelRef,
    time: Timestamp,
    turns: Vec<ImportedTurn>,
    current: Option<Turn>,
    left_out: BTreeMap<String, usize>,
    spans: Vec<Span>,
    deliveries: BTreeSet<usize>,
    relatives: Relatives<'a>,
    additions: Vec<ImportedAddition>,
}

impl Builder<'_> {
    fn segment(&mut self, offset: u64, key: String, segment: &Segment, opens_turn: bool) {
        match &segment.value {
            SegmentValue::User(user) => {
                self.close();
                self.time = user.created_at.map_or(self.time, Timestamp::from_millis);
                let end = segment.value.end().unwrap_or(offset);
                let text = slice(&self.data.buffer, offset, end);
                self.span(&key, Role::User, offset, text, None);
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
                self.push(key.clone(), Role::Assistant, tool_call(key.clone(), tool));
                self.spawned_card(&key, tool);
            }
            SegmentValue::AgentMessage(message) => {
                let text = slice(
                    &self.data.buffer,
                    segment.value.start().unwrap_or(offset),
                    segment.value.end().unwrap_or(offset),
                );
                let Some(text) = self.agent_text(message, text.trim()) else {
                    *self.left_out.entry("AgentMessage".to_owned()).or_insert(0) += 1;
                    return;
                };
                if opens_turn {
                    self.close();
                }
                self.push(key, Role::User, vec![ContentBlock::Text { text }]);
            }
            _ => {}
        }
    }

    /// O texto que o Trama entrega de uma mensagem entre agentes, ou `None` sem um equivalente.
    fn agent_text(&self, message: &AgentMessageSegment, text: &str) -> Option<String> {
        let kind = message.kind.as_ref()?;
        let sender = self.relatives.sender(
            message.sender_thread_id.as_ref(),
            message.sender_title.as_deref(),
        );
        let trama = sender.and_then(|id| self.relatives.trama(id));
        let title = message
            .sender_title
            .as_deref()
            .filter(|title| !title.is_empty());
        match kind.name.as_str() {
            "Completion" => {
                let (attributes, body) = tagged_text(text, COMPLETION_TAG);
                let status = kind
                    .status
                    .as_deref()
                    .and_then(status_name)
                    .or_else(|| attribute(attributes, "status").and_then(status_name))?;
                let from = trama
                    .map(|thread| thread.to_string())
                    .or_else(|| attribute(attributes, "from").map(str::to_owned))
                    .or_else(|| sender.or(title).map(str::to_owned))?;
                Some(format!(
                    "<{COMPLETION_TAG} from=\"{}\" status=\"{status}\">\n{body}\n</{COMPLETION_TAG}>",
                    quoted(&from)
                ))
            }
            "Direct" => {
                let (attributes, body) = tagged_text(text, MESSAGE_TAG);
                if body.trim().is_empty() {
                    return None;
                }
                let from = attribute(attributes, "from").or(title).or(sender)?;
                let sender_id = trama
                    .map(|thread| thread.to_string())
                    .or_else(|| attribute(attributes, "sender_id").map(str::to_owned))
                    .or_else(|| sender.map(str::to_owned))?;
                Some(format!(
                    "<{MESSAGE_TAG} from=\"{}\" sender_id=\"{}\">\n{body}\n</{MESSAGE_TAG}>",
                    quoted(from),
                    quoted(&sender_id)
                ))
            }
            _ => None,
        }
    }

    /// A saída do `spawn_subthread` na tool que abriu uma filha de subagente que já entrou no
    /// Trama, para o transcript mostrar o card dela.
    fn spawned_card(&mut self, key: &str, tool: &ToolUseSegment) {
        if !SPAWN_TOOLS.contains(&tool.name.as_str()) {
            return;
        }
        let Some(output) = tool.output.as_deref() else {
            return;
        };
        let Some((thread, delta)) = self.spawn_output(output) else {
            return;
        };
        let mut result = serde_json::json!({
            "thread_id": thread.to_string(),
            "url": format!("{THREAD_LINK}{thread}"),
            "status": "started",
        });
        if delta["status"] == "start_failed" {
            result["status"] = "start_failed".into();
            result["error"] = delta["error"].clone();
        }
        let id = if tool.id.is_empty() { key } else { &tool.id };
        self.additions.push(ImportedAddition::ToolCall {
            key: format!("{key}#subthread"),
            segment: key.to_owned(),
            tool_call_id: id.to_owned(),
            name: Some(SPAWN_SUBTHREAD.to_owned()),
            raw_output: Value::String(result.to_string()),
        });
    }

    /// A saída da tool nomeia a filha no campo `thread_id`.
    fn spawn_output(&self, text: &str) -> Option<(trama_core::ThreadId, Value)> {
        let result = serde_json::Deserializer::from_str(text)
            .into_iter::<Value>()
            .next()?
            .ok()?;
        let child = self
            .relatives
            .spawned_child(result.get("thread_id")?.as_str()?)?;
        Some((child, result))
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
        let shown = without_replies(text);
        self.span(&key, Role::Assistant, from, text, Some(&shown));
        if shown.trim().is_empty() {
            return;
        }
        let content = blocks(ExternalEvent::Message {
            kind: MessageKind::Agent,
            message_id: key.clone(),
            content: vec![ExternalContent::Text { text: shown }],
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
        let actor = self
            .data
            .agent_actors
            .iter()
            .find(|entry| entry.key == *actor)?;
        if let Some(identity) = actor.value.acp_identity() {
            let provider = identity.get("agent_id").and_then(Value::as_str).map_or(
                self.fallback_model.provider_id.as_str(),
                super::agents::provider_id,
            );
            return Some(ModelRef::new(
                provider,
                acp_model_name(identity)
                    .unwrap_or_else(|| crate::agents::CONFIGURED_MODEL.to_owned()),
            ));
        }
        actor
            .value
            .model
            .clone()
            .filter(|model| !model.provider.is_empty() && !model.model.is_empty())
            .map(|model| ModelRef::new(model.provider, model.model))
    }

    /// Guarda o texto que o segmento pôs na mensagem, para os comentários acharem o trecho.
    fn span(&mut self, key: &str, role: Role, start: u64, text: &str, shown: Option<&str>) {
        if let Ok(start) = usize::try_from(start) {
            self.spans.push(Span {
                key: key.to_owned(),
                role,
                start,
                text: text.to_owned(),
                prose: shown
                    .filter(|shown| *shown != text)
                    .map(|shown| Prose::with_replies(text, shown)),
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
        self.span(key, Role::Assistant, from.max(start), text, None);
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
        let model = turn.model.unwrap_or_else(|| self.fallback_model.clone());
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
            additions: self.additions,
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
    patch.status = Patch::Set(
        match tool
            .acp_status()
            .or_else(|| tool.status.as_ref().map(|tag| tag.0.as_str()))
        {
            Some("Pending") => ToolCallStatus::Pending,
            Some("InProgress" | "Running") => ToolCallStatus::InProgress,
            Some("Succeeded" | "Completed") => ToolCallStatus::Completed,
            Some("Failed") => ToolCallStatus::Failed,
            _ => ToolCallStatus::Cancelled,
        },
    );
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

/// The tag of a subagent's report to its parent, as the Delta and the Trama write it.
const COMPLETION_TAG: &str = "subagent-completion";
/// The tag of a message from another agent, as the Delta and the Trama write it.
const MESSAGE_TAG: &str = "agent-message";

/// The attributes of the opening tag and the body of `<tag …>\nbody\n</tag>`, the form in which
/// the Delta writes a message between agents (`agent_message_body_range`); a text without the tag
/// is all body.
fn tagged_text<'t>(text: &'t str, tag: &str) -> (&'t str, &'t str) {
    let parts = text
        .strip_prefix(&format!("<{tag}"))
        .and_then(|rest| rest.strip_suffix(&format!("</{tag}>")))
        .and_then(|rest| rest.split_once('>'));
    let Some((attributes, body)) = parts else {
        return ("", text);
    };
    let body = body.strip_prefix('\n').unwrap_or(body);
    (attributes, body.strip_suffix('\n').unwrap_or(body))
}

/// The value of the attribute in the attributes of a tag.
fn attribute<'t>(attributes: &'t str, name: &str) -> Option<&'t str> {
    let (_, rest) = attributes.split_once(&format!(" {name}=\""))?;
    rest.split_once('"').map(|(value, _)| value)
}

/// The status of a report as the Trama writes it, from the Delta's variant.
fn status_name(variant: &str) -> Option<&'static str> {
    match variant {
        "Completed" | "completed" => Some("completed"),
        "Failed" | "failed" => Some("failed"),
        "Cancelled" | "Canceled" | "cancelled" | "canceled" => Some("cancelled"),
        _ => None,
    }
}

fn quoted(text: &str) -> String {
    text.replace('"', "'")
}
