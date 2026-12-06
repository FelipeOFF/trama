//! Os formatos JSON do CLI do Delta 0.29.1, como o spike do #179 os viu
//! (`docs/research/m6-delta-import-spike.md` e `docs/research/delta-shapes/`).
//!
//! Os tipos leem só o que o importador usa e ignoram os campos que não conhecem. Um campo que falta
//! ou chega `null` fica com o valor vazio, porque o Delta muda o formato entre versões. Os enums
//! do Delta chegam como `{"$variant": nome, "$value": conteúdo}`, e as âncoras sobre o `buffer`
//! chegam já resolvidas em `$resolved_offset`.

use std::collections::BTreeMap;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub use super::anchors::Anchors;

/// Lê o campo como `T` e troca o `null` pelo valor padrão.
fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

/// Uma página do `thread list --json`: a lista das threads ou um objeto com a lista e o cursor da
/// página seguinte.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ListPage {
    Threads(Vec<ListedThread>),
    Page {
        #[serde(deserialize_with = "or_default")]
        threads: Vec<ListedThread>,
        #[serde(default)]
        next_cursor: Option<PageCursor>,
    },
}

impl ListPage {
    /// As threads da página e o cursor da seguinte, quando há uma.
    pub fn into_parts(self) -> (Vec<ListedThread>, Option<String>) {
        match self {
            Self::Threads(threads) => (threads, None),
            Self::Page {
                threads,
                next_cursor,
            } => (threads, next_cursor.as_ref().and_then(PageCursor::argument)),
        }
    }
}

/// O cursor de uma página, em texto, para o `--cursor`; `None` sem página seguinte.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum PageCursor {
    Index(u64),
    Token(String),
}

impl PageCursor {
    fn argument(&self) -> Option<String> {
        match self {
            Self::Index(index) => Some(index.to_string()),
            Self::Token(token) => (!token.is_empty()).then(|| token.clone()),
        }
    }
}

/// Uma thread do `thread list --json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ListedThread {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub archived: bool,
    #[serde(default)]
    pub join_id: Option<String>,
    #[serde(default)]
    pub created_at_utc: Option<String>,
    #[serde(default)]
    pub generated_title: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub keywords: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub intents: Vec<String>,
}

impl ListedThread {
    /// O título que a pessoa vê: o nome, ou o título gerado quando a thread não tem nome.
    pub fn title(&self) -> String {
        [&self.name, &self.generated_title]
            .into_iter()
            .flatten()
            .map(|title| title.trim())
            .find(|title| !title.is_empty())
            .unwrap_or("(sem título)")
            .to_owned()
    }
}

/// O `thread tree <id> --json`: a raiz e as threads abaixo dela.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ThreadTree {
    pub root_id: String,
    #[serde(default)]
    pub root_name: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub threads: Vec<TreeNode>,
    #[serde(default)]
    pub next_cursor: Option<PageCursor>,
}

impl ThreadTree {
    /// O cursor da página seguinte, quando há uma.
    pub fn next_cursor(&self) -> Option<String> {
        self.next_cursor.as_ref().and_then(PageCursor::argument)
    }
}

/// Uma thread da árvore: um fork, uma subthread ou a de um subagente (`agent_spawned`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct TreeNode {
    pub id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub archived: bool,
    #[serde(default, deserialize_with = "or_default")]
    pub agent_spawned: bool,
}

/// O `thread data <id> --json`: o `ThreadData` inteiro, a fonte de verdade da thread.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ThreadData {
    /// O transcript inteiro, como texto.
    #[serde(default, deserialize_with = "or_default")]
    pub buffer: String,
    /// Os segmentos do transcript, cada um com a âncora no `buffer`.
    #[serde(default, deserialize_with = "or_default")]
    pub messages: Vec<Segment>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub model: Option<ModelRef>,
    #[serde(default, deserialize_with = "or_default")]
    pub agent_actors: Vec<Entry<AgentActor>>,
    #[serde(default)]
    pub search_summary: Option<SearchSummary>,
    #[serde(default)]
    pub parent: Option<ParentRef>,
    /// `Delta` ou `Acp{agent_id}`, quando o Delta grava a escolha.
    #[serde(default)]
    pub harness_selection: Option<Value>,
    /// `delta-img://<uuid>` → `oid`; os bytes ficam no `data.sqlite` (L125).
    #[serde(default)]
    pub image_blobs: Option<Value>,
    #[serde(default)]
    pub images: Option<Value>,
    #[serde(default)]
    pub comment_set: Option<CommentSet>,
    /// Where each comment was delivered: the comment's id and an anchor on the `buffer`.
    #[serde(default, deserialize_with = "or_default")]
    pub comment_deliveries: Vec<Value>,
    /// The agent's `<comment-reply>` blocks: an anchor on the `buffer` and the id of the reply.
    #[serde(default, deserialize_with = "or_default")]
    pub agent_comment_replies: Vec<Value>,
    #[serde(default)]
    pub token_usage: Option<TokenUsage>,
    #[serde(default)]
    pub thinking_enabled: Option<bool>,
    #[serde(default, deserialize_with = "or_default")]
    pub turn_summaries: Vec<Value>,
    /// The resolved anchors of the whole `data`, which resolve the anchors the CLI leaves without
    /// `$resolved_offset`, such as the targets of the comments.
    #[serde(skip)]
    pub anchors: Anchors,
    /// The comments that each person's message delivered to the agent, as the `show --format
    /// full` prints them: the message's range on the `buffer` and its `<comments>` blocks. The
    /// delivered `<quote>` is the passage of a comment whose target no resolved anchor reaches
    /// (L130).
    #[serde(skip)]
    pub(super) delivered_comments: Vec<(std::ops::Range<usize>, String)>,
}

impl ThreadData {
    /// The `data` from its JSON, with the index of its resolved anchors.
    pub fn from_value(value: Value) -> Result<Self, serde_json::Error> {
        let anchors = Anchors::collect(&value);
        let mut data: Self = serde_json::from_value(value)?;
        data.anchors = anchors;
        Ok(data)
    }

    /// The `data` with the comments that the `show --format full` of the same thread says each
    /// person's message delivered.
    #[must_use]
    pub fn with_show(mut self, show: &ShowFull) -> Self {
        self.delivered_comments.clear();
        if show.buffer != self.buffer {
            return self;
        }
        let messages: BTreeMap<_, _> = show
            .messages
            .iter()
            .filter(|message| message.role == "user")
            .map(|message| (message.number, message))
            .collect();
        self.delivered_comments = show
            .comments
            .iter()
            .filter_map(|shown| {
                let message = messages.get(&shown.message?)?;
                let start = usize::try_from(message.start_byte?).ok()?;
                let end = usize::try_from(message.end_byte?).ok()?;
                self.buffer.get(start..end)?;
                Some((start..end, shown.comments.clone()?))
            })
            .collect();
        self.delivered_comments
            .sort_by_key(|(range, _)| range.start);
        self
    }

    /// The images of the thread: the `delta-img://` URL of each and the `oid` of its bytes in
    /// hex, in the order of the `data`.
    pub fn image_blobs(&self) -> Vec<(String, String)> {
        let Some(blobs) = &self.image_blobs else {
            return Vec::new();
        };
        let pairs: Vec<(Option<&str>, &Value)> = match blobs {
            Value::Array(items) => items
                .iter()
                .map(|item| (item.get("key").and_then(Value::as_str), &item["value"]))
                .collect(),
            Value::Object(items) => items
                .iter()
                .map(|(url, value)| (Some(url.as_str()), value))
                .collect(),
            _ => Vec::new(),
        };
        pairs
            .into_iter()
            .filter_map(|(url, value)| Some((url?.to_owned(), oid_hex(value)?)))
            .collect()
    }
    /// Se a thread está vazia: o `buffer` vazio e nenhum segmento.
    pub const fn is_empty(&self) -> bool {
        self.buffer.is_empty() && self.messages.is_empty()
    }

    /// O agente da thread: o `harness_selection` e, sem ele, a identidade dos atores.
    pub fn harness(&self) -> Harness {
        if let Some(selection) = &self.harness_selection {
            return Harness::from_selection(selection);
        }
        self.agent_actors
            .iter()
            .filter_map(|actor| actor.value.identity.as_ref())
            .map(Harness::from_selection)
            .find(|harness| matches!(harness, Harness::Acp { .. }))
            .unwrap_or(Harness::Delta)
    }

    /// O modelo que o Delta guardou da sessão do agente ACP, na identidade de um ator.
    pub fn acp_model(&self) -> Option<String> {
        self.agent_actors
            .iter()
            .filter_map(|actor| actor.value.acp_identity())
            .find_map(acp_model_name)
    }

    /// O modelo da thread e, sem ele, o do primeiro ator que diz um.
    pub fn model(&self) -> Option<ModelRef> {
        self.model.clone().or_else(|| {
            self.agent_actors
                .iter()
                .find_map(|actor| actor.value.model.clone())
        })
    }

    /// Quantas imagens a thread guarda.
    pub fn image_count(&self) -> usize {
        self.image_blobs
            .as_ref()
            .or(self.images.as_ref())
            .map_or(0, |images| match images {
                Value::Array(items) => items.len(),
                Value::Object(items) => items.len(),
                _ => 0,
            })
    }

    /// Quantos segmentos há de cada variante, pelo nome do Delta.
    pub fn segment_counts(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for segment in &self.messages {
            *counts
                .entry(segment.value.variant().to_owned())
                .or_insert(0) += 1;
        }
        counts
    }
}

/// Um par de um mapa do Delta, que o JSON traz como lista de `{key, value}`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Entry<T> {
    #[serde(default)]
    pub key: Value,
    pub value: T,
}

/// Um ator de agente da thread.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AgentActor {
    #[serde(default)]
    pub model: Option<ModelRef>,
    #[serde(default)]
    pub identity: Option<Value>,
}

impl AgentActor {
    pub(super) fn acp_identity(&self) -> Option<&Value> {
        let (kind, content) = tagged(self.identity.as_ref()?);
        (kind == "Acp").then_some(content)
    }
}

pub(super) fn acp_model_name(identity: &Value) -> Option<String> {
    identity.get("model").and_then(model_name)
}

/// O modelo: o provider do Delta e o id do modelo nele.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelRef {
    #[serde(default, deserialize_with = "or_default")]
    pub provider: String,
    #[serde(default, deserialize_with = "or_default")]
    pub model: String,
}

/// O resumo de busca que o Delta gera.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct SearchSummary {
    #[serde(default)]
    pub generated_title: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub keywords: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub intents: Vec<String>,
}

/// A thread mãe de um fork ou de uma subthread.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ParentRef {
    #[serde(default)]
    pub thread_id: Option<RelatedThreadId>,
    #[serde(default)]
    pub kind: Option<Value>,
    #[serde(default, deserialize_with = "or_default")]
    pub agent_spawned: bool,
    /// Até onde o `buffer` da filha é o transcript herdado da mãe: uma âncora resolvida ou o
    /// deslocamento.
    #[serde(default)]
    pub inherited_transcript_end: Option<Value>,
}

impl ParentRef {
    /// O fim do transcript herdado no `buffer` da filha, quando o Delta o resolveu.
    pub fn inherited_end(&self) -> Option<u64> {
        let end = self.inherited_transcript_end.as_ref()?;
        end.as_u64()
            .or_else(|| end.get("$resolved_offset")?.as_u64())
    }
}

/// Os comentários da thread: cada um com o alvo no `buffer` da thread e o texto no `buffer`
/// próprio do conjunto.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CommentSet {
    #[serde(default, deserialize_with = "or_default")]
    pub buffer: String,
    #[serde(default, deserialize_with = "or_default")]
    pub comments: Vec<Value>,
}

/// O `oid` de uma imagem em hex: o texto, os bytes ou o `oid` de um `BlobRef`.
fn oid_hex(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.to_ascii_lowercase()),
        Value::Array(bytes) if !bytes.is_empty() => bytes
            .iter()
            .map(|byte| {
                let byte = u8::try_from(byte.as_u64()?).ok()?;
                Some(format!("{byte:02x}"))
            })
            .collect(),
        Value::Object(object) => object
            .get("oid")
            .or_else(|| object.get("$value"))
            .and_then(oid_hex),
        _ => None,
    }
}

/// O uso de tokens somado da thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct TokenUsage {
    #[serde(default, deserialize_with = "or_default")]
    pub input_tokens: u64,
    #[serde(default, deserialize_with = "or_default")]
    pub output_tokens: u64,
    #[serde(default, deserialize_with = "or_default")]
    pub cache_creation_input_tokens: u64,
    #[serde(default, deserialize_with = "or_default")]
    pub cache_read_input_tokens: u64,
}

/// O agente que roda a thread no Delta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Harness {
    /// O motor do próprio Delta.
    Delta,
    /// Um agente ACP, como o `claude-acp`.
    Acp { agent_id: Option<String> },
}

/// O nome e o conteúdo de uma variante do Delta: `"Nome"`, `{"$variant": "Nome", "$value": ...}`
/// ou `{"Nome": ...}`.
fn tagged(value: &Value) -> (&str, &Value) {
    match value {
        Value::String(name) => (name.as_str(), &Value::Null),
        Value::Object(object) => match object.get("$variant").and_then(Value::as_str) {
            Some(name) => (name, object.get("$value").unwrap_or(&Value::Null)),
            None => object
                .iter()
                .next()
                .map_or(("", &Value::Null), |(name, content)| {
                    (name.as_str(), content)
                }),
        },
        _ => ("", &Value::Null),
    }
}

/// O nome de um modelo: o texto, ou o `model` ou `id` de um objeto.
fn model_name(value: &Value) -> Option<String> {
    match value {
        Value::String(name) => Some(name.trim().to_owned()).filter(|name| !name.is_empty()),
        Value::Object(object) => ["model", "id", "$value"]
            .into_iter()
            .find_map(|field| object.get(field).and_then(model_name)),
        _ => None,
    }
}

impl Harness {
    /// O agente de uma escolha do Delta: `"Delta"`, `{"$variant": "Acp", "$value": {...}}` ou
    /// `{"Acp": {...}}`.
    fn from_selection(selection: &Value) -> Self {
        let (name, content) = tagged(selection);
        if name == "Acp" {
            let agent_id = content
                .get("agent_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            Self::Acp { agent_id }
        } else {
            Self::Delta
        }
    }
}

/// Um segmento do transcript: a âncora no `buffer` e o conteúdo.
#[derive(Debug, Clone, Deserialize)]
pub struct Segment {
    #[serde(default)]
    pub key: Anchor,
    pub value: SegmentValue,
}

/// Uma âncora do Delta sobre o `buffer`, já resolvida pelo CLI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Anchor {
    #[serde(rename = "$resolved_offset", default)]
    pub resolved_offset: Option<u64>,
    /// O lugar da âncora no CRDT do Delta: o fragmento e o deslocamento nele, que não mudam
    /// quando o texto antes dela muda.
    #[serde(rename = "$value", default)]
    pub place: Option<Value>,
}

impl Anchor {
    /// Uma chave que não muda entre exportações: o fragmento da âncora no CRDT, ou o lugar
    /// inteiro quando ele não tem fragmento. `None` numa âncora só com o deslocamento.
    pub fn stable_key(&self) -> Option<String> {
        let place = self.place.as_ref()?;
        Some(place.get("fragment_id").unwrap_or(place).to_string())
    }
}

fn named_offset(value: &Value, field: &str) -> Option<u64> {
    value.get(field)?.get("$resolved_offset")?.as_u64()
}

fn layout_offset(layout: &Value, field: &str) -> Option<u64> {
    layout
        .get("range")
        .and_then(|range| named_offset(range, field))
        .or_else(|| named_offset(layout, field))
}

/// O nome de uma variante simples do Delta: `{"$variant": "Succeeded"}` ou `"Succeeded"`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tag(pub String);

impl<'de> Deserialize<'de> for Tag {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Plain(String),
            Tagged {
                #[serde(rename = "$variant")]
                variant: String,
            },
        }
        Ok(match Repr::deserialize(deserializer)? {
            Repr::Plain(variant) | Repr::Tagged { variant } => Self(variant),
        })
    }
}

/// O conteúdo de um segmento, pelas variantes que o spike contou nas threads.
#[derive(Debug, Clone)]
pub enum SegmentValue {
    User(UserSegment),
    AssistantTurn(AssistantTurnSegment),
    Thinking(ThinkingSegment),
    ToolUse(ToolUseSegment),
    AgentMessage(AgentMessageSegment),
    SessionMessage(SessionMessageSegment),
    ExternalEdits(Value),
    Notice(Value),
    InteractiveShell(Value),
    HarnessNotice(Value),
    ComposerDraft(Value),
    WorktreesUpdated(Value),
    /// Uma variante que o spike não viu, com o conteúdo como veio.
    Other {
        variant: String,
        value: Value,
    },
}

impl SegmentValue {
    /// O nome da variante no Delta.
    pub fn variant(&self) -> &str {
        match self {
            Self::User(_) => "User",
            Self::AssistantTurn(_) => "AssistantTurn",
            Self::Thinking(_) => "Thinking",
            Self::ToolUse(_) => "ToolUse",
            Self::AgentMessage(_) => "AgentMessage",
            Self::SessionMessage(_) => "SessionMessage",
            Self::ExternalEdits(_) => "ExternalEdits",
            Self::Notice(_) => "Notice",
            Self::InteractiveShell(_) => "InteractiveShell",
            Self::HarnessNotice(_) => "HarnessNotice",
            Self::ComposerDraft(_) => "ComposerDraft",
            Self::WorktreesUpdated(_) => "WorktreesUpdated",
            Self::Other { variant, .. } => variant,
        }
    }

    /// A primeira posição que o segmento reserva, incluindo a quebra antes de um enclosure.
    pub fn start(&self) -> Option<u64> {
        self.enclosure()
            .and_then(|enclosure| named_offset(enclosure, "storage_start"))
            .or_else(|| {
                self.layout()
                    .and_then(|layout| layout_offset(layout, "start"))
            })
    }

    /// O fim da faixa reservada, sem as âncoras de metadados internos ou de grupos de ações.
    pub fn end(&self) -> Option<u64> {
        match self {
            Self::Thinking(thinking) => [&thinking.range_end, &thinking.content_end]
                .into_iter()
                .flatten()
                .filter_map(|anchor| anchor.resolved_offset)
                .max(),
            _ => self
                .enclosure()
                .and_then(|enclosure| named_offset(enclosure, "content_end"))
                .or_else(|| {
                    self.layout()
                        .and_then(|layout| layout_offset(layout, "end"))
                }),
        }
    }

    fn enclosure(&self) -> Option<&Value> {
        match self {
            Self::User(user) => user.enclosure.as_ref(),
            Self::ComposerDraft(value) | Self::Other { value, .. } => value.get("enclosure"),
            _ => None,
        }
    }

    fn layout(&self) -> Option<&Value> {
        match self {
            Self::ToolUse(tool) => tool.layout.as_ref(),
            Self::AgentMessage(message) => message.layout.as_ref(),
            Self::SessionMessage(message) => message.layout.as_ref(),
            Self::ExternalEdits(value)
            | Self::Notice(value)
            | Self::InteractiveShell(value)
            | Self::HarnessNotice(value)
            | Self::WorktreesUpdated(value)
            | Self::Other { value, .. } => value.get("layout"),
            _ => None,
        }
    }

    /// O segmento de uma variante e do conteúdo dela.
    fn from_tagged(variant: String, value: Value) -> Result<Self, serde_json::Error> {
        Ok(match variant.as_str() {
            "User" => Self::User(serde_json::from_value(value)?),
            "AssistantTurn" => Self::AssistantTurn(serde_json::from_value(value)?),
            "Thinking" => Self::Thinking(serde_json::from_value(value)?),
            "ToolUse" => Self::ToolUse(serde_json::from_value(value)?),
            "AgentMessage" => Self::AgentMessage(serde_json::from_value(value)?),
            "SessionMessage" => Self::SessionMessage(serde_json::from_value(value)?),
            _ => Self::untyped(variant, value),
        })
    }

    /// O segmento de uma variante que o import guarda como veio.
    fn untyped(variant: String, value: Value) -> Self {
        let build: fn(Value) -> Self = match variant.as_str() {
            "ExternalEdits" => Self::ExternalEdits,
            "Notice" => Self::Notice,
            "InteractiveShell" => Self::InteractiveShell,
            "HarnessNotice" => Self::HarnessNotice,
            "ComposerDraft" => Self::ComposerDraft,
            "WorktreesUpdated" => Self::WorktreesUpdated,
            _ => return Self::Other { variant, value },
        };
        build(value)
    }
}

impl<'de> Deserialize<'de> for SegmentValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Tagged {
            #[serde(rename = "$variant")]
            variant: String,
            #[serde(rename = "$value", default)]
            value: Value,
        }
        let tagged = Tagged::deserialize(deserializer)?;
        // Uma variante sem conteúdo lê como um objeto vazio, com os campos no padrão.
        let value = match tagged.value {
            Value::Null => Value::Object(serde_json::Map::new()),
            value => value,
        };
        Self::from_tagged(tagged.variant, value).map_err(D::Error::custom)
    }
}

/// Uma mensagem da pessoa.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UserSegment {
    #[serde(default)]
    pub author_name: Option<String>,
    /// O ator da pessoa, o mesmo do `creator` dos comentários dela.
    #[serde(default)]
    pub author_uuid: Option<Value>,
    /// Em milissegundos desde a época.
    #[serde(default)]
    pub created_at: Option<i64>,
    #[serde(default)]
    pub enclosure: Option<Value>,
    #[serde(default)]
    pub routed_submission: Option<Value>,
}

/// O começo de um turno do agente.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AssistantTurnSegment {
    #[serde(default)]
    pub agent_actor_id: Option<Value>,
    #[serde(default)]
    pub identity: Option<Value>,
    #[serde(default)]
    pub created_at: Option<i64>,
    #[serde(default)]
    pub completed_at: Option<i64>,
    #[serde(default)]
    pub request_context: Option<Value>,
    #[serde(default, deserialize_with = "or_default")]
    pub agent_plans: Vec<Value>,
}

/// Um bloco de thinking: o texto é a faixa do `buffer` até as âncoras.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ThinkingSegment {
    #[serde(default)]
    pub title_end: Option<Anchor>,
    #[serde(default)]
    pub content_end: Option<Anchor>,
    #[serde(default)]
    pub range_end: Option<Anchor>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub legacy_signature: Option<String>,
}

/// Uma tool call com o input e a saída guardada.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ToolUseSegment {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    #[serde(default, deserialize_with = "or_default")]
    pub name: String,
    /// O input, um JSON em texto.
    #[serde(default, deserialize_with = "or_default")]
    pub input: String,
    #[serde(default)]
    pub output: Option<String>,
    /// `Succeeded`, `Failed` ou `Canceled`.
    #[serde(default)]
    pub status: Option<Tag>,
    #[serde(default)]
    pub thought_signature: Option<String>,
    /// O `ExternalToolCallStateStub` de uma thread ACP: o título e o tipo que o agente deu.
    #[serde(default)]
    pub state: Option<Value>,
    /// As faixas que a tool reserva no `buffer`, só com espaço: o nome, o input e a saída ficam
    /// nos campos.
    #[serde(default)]
    pub layout: Option<Value>,
}

impl ToolUseSegment {
    /// O título que o agente ACP deu à tool call, no `state`.
    pub fn acp_title(&self) -> Option<&str> {
        self.acp_state()?
            .get("name")?
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty())
    }

    /// O tipo ACP da tool call (`Read`, `Edit`, `Execute`…), no `state`.
    pub fn acp_kind(&self) -> Option<&str> {
        let (kind, _) = tagged(self.acp_state()?.get("kind")?);
        (!kind.is_empty()).then_some(kind)
    }

    pub(super) fn acp_status(&self) -> Option<&str> {
        let (status, _) = tagged(self.acp_state()?.get("status")?);
        (!status.is_empty()).then_some(status)
    }

    fn acp_state(&self) -> Option<&Value> {
        let state = self.state.as_ref()?;
        state
            .get("$value")
            .or(Some(state))
            .filter(|state| state.is_object())
    }
}

/// Uma mensagem entre agentes (`Completion` ou `Direct`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AgentMessageSegment {
    #[serde(default)]
    pub kind: Option<AgentMessageKind>,
    #[serde(default)]
    pub sender_thread_id: Option<RelatedThreadId>,
    #[serde(default)]
    pub sender_title: Option<String>,
    #[serde(default)]
    pub message_id: Option<Value>,
    #[serde(default)]
    pub layout: Option<Value>,
}

/// O tipo de uma mensagem entre agentes: `Completion` ou `Direct`, e o status que o tipo traz,
/// como em `{"$variant": "Completion", "$value": {"$variant": "Completed"}}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentMessageKind {
    pub name: String,
    pub status: Option<String>,
}

impl<'de> Deserialize<'de> for AgentMessageKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let (name, content) = tagged(&value);
        let (status, _) = tagged(content);
        Ok(Self {
            name: name.to_owned(),
            status: (!status.is_empty()).then(|| status.to_owned()),
        })
    }
}

/// Uma mensagem de sessão com outra thread (`Sent` ou `Received`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SessionMessageSegment {
    #[serde(default)]
    pub direction: Option<Tag>,
    #[serde(default)]
    pub peer_thread_id: Option<RelatedThreadId>,
    #[serde(default)]
    pub peer_title: Option<String>,
    #[serde(default)]
    pub layout: Option<Value>,
}

/// Referência a outra thread dentro do `data`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum RelatedThreadId {
    History {
        history_id: String,
        timeline_id: TimelineId,
    },
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TimelineId {
    pub timestamp: u64,
    #[serde(default)]
    pub actor_id: Value,
}

impl RelatedThreadId {
    /// Se a referência aponta a thread do `thread list` com o id `listed`.
    ///
    /// O id que o CLI lista é o `ThreadId` do Delta em texto: o `MessagePack` de
    /// `[history_id, [timestamp, actor]]` em base64 (`<ThreadId as Display>::fmt` no decompilado).
    /// A referência estruturada inclui o ator da linha do tempo na identidade.
    pub fn names(&self, listed: &str) -> bool {
        match self {
            Self::Text(id) => id == listed,
            Self::History { .. } => self
                .identity()
                .is_some_and(|identity| listed_thread_id(listed) == Some(identity)),
        }
    }

    pub(super) fn identity(&self) -> Option<ThreadIdentity> {
        let Self::History {
            history_id,
            timeline_id,
        } = self
        else {
            return None;
        };
        Some(ThreadIdentity {
            history: id_bytes(history_id)?.try_into().ok()?,
            timestamp: timeline_id.timestamp,
            actor: TimelineActor::from_json(&timeline_id.actor_id)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ThreadIdentity {
    history: [u8; 16],
    timestamp: u64,
    actor: TimelineActor,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum TimelineActor {
    Commit([u8; 20]),
    Uuid([u8; 16]),
}

impl TimelineActor {
    fn from_json(value: &Value) -> Option<Self> {
        let id = id_bytes(value.get("$value")?.as_str()?)?;
        match value.get("$variant")?.as_str()? {
            "Commit" => Some(Self::Commit(id.try_into().ok()?)),
            "Uuid" => Some(Self::Uuid(id.try_into().ok()?)),
            _ => None,
        }
    }

    /// `ActorIdStub::encode_versioned` writes `[tag, bin]`.
    fn from_message_pack(reader: &mut MessagePack<'_>) -> Option<Self> {
        reader.byte(0x92)?;
        match reader.uint()? {
            0 => Some(Self::Commit(reader.bin()?.try_into().ok()?)),
            1 => Some(Self::Uuid(reader.bin()?.try_into().ok()?)),
            _ => None,
        }
    }
}

/// A identidade inteira codificada em base64 pelo `thread list`.
pub(super) fn listed_thread_id(listed: &str) -> Option<ThreadIdentity> {
    use base64::Engine as _;
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    let bytes = [STANDARD, URL_SAFE, STANDARD_NO_PAD, URL_SAFE_NO_PAD]
        .iter()
        .find_map(|engine| engine.decode(listed).ok())?;
    let mut reader = MessagePack(&bytes);
    reader.byte(0x92)?;
    let history = reader.bin()?.try_into().ok()?;
    reader.byte(0x92)?;
    let timestamp = reader.uint()?;
    let actor = TimelineActor::from_message_pack(&mut reader)?;
    reader.0.is_empty().then_some(ThreadIdentity {
        history,
        timestamp,
        actor,
    })
}

/// Os bytes de um id: em hex, com ou sem hífens, ou em base64.
fn id_bytes(id: &str) -> Option<Vec<u8>> {
    let hex: String = id.chars().filter(|char| *char != '-').collect();
    if hex.len().is_multiple_of(2)
        && !hex.is_empty()
        && hex.chars().all(|char| char.is_ascii_hexdigit())
    {
        return (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
            .collect();
    }
    base64::Engine::decode(&base64::engine::general_purpose::STANDARD, id).ok()
}

/// A leitura do pouco de `MessagePack` que um id de thread do Delta usa.
struct MessagePack<'a>(&'a [u8]);

impl MessagePack<'_> {
    fn take(&mut self, count: usize) -> Option<&[u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self, expected: u8) -> Option<()> {
        (self.take(1)? == [expected]).then_some(())
    }

    fn number(&mut self, size: usize) -> Option<u64> {
        Some(
            self.take(size)?
                .iter()
                .fold(0, |number, byte| (number << 8) | u64::from(*byte)),
        )
    }

    fn bin(&mut self) -> Option<&[u8]> {
        let size = match self.take(1)?[0] {
            0xc4 => self.number(1)?,
            0xc5 => self.number(2)?,
            0xc6 => self.number(4)?,
            _ => return None,
        };
        self.take(usize::try_from(size).ok()?)
    }

    fn uint(&mut self) -> Option<u64> {
        match self.take(1)?[0] {
            small @ 0x00..=0x7f => Some(u64::from(small)),
            0xcc => self.number(1),
            0xcd => self.number(2),
            0xce => self.number(4),
            0xcf => self.number(8),
            _ => None,
        }
    }
}

/// O `thread show <id> --format full`: o Delta devolve uma lista com a thread.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ShowOutput {
    Many(Vec<ShowFull>),
    One(ShowFull),
}

impl ShowOutput {
    /// A thread `id` da saída.
    pub fn into_thread(self, id: &str) -> Option<ShowFull> {
        match self {
            Self::One(show) => (show.id == id).then_some(show),
            Self::Many(shows) => shows.into_iter().find(|show| show.id == id),
        }
    }
}

/// Uma thread do `show --format full`: as mensagens com horário e os comentários.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ShowFull {
    #[serde(default, deserialize_with = "or_default")]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub buffer: String,
    #[serde(default, deserialize_with = "or_default")]
    pub messages: Vec<ShownMessage>,
    #[serde(default, deserialize_with = "or_default")]
    pub comments: Vec<ShownComment>,
    #[serde(default, deserialize_with = "or_default")]
    pub participant_names: Vec<String>,
}

/// Uma mensagem do `show`: o número, o papel, a faixa no `buffer` e o horário em UTC.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ShownMessage {
    #[serde(default, deserialize_with = "or_default")]
    pub number: u64,
    #[serde(default, deserialize_with = "or_default")]
    pub role: String,
    #[serde(default)]
    pub start_byte: Option<u64>,
    #[serde(default)]
    pub end_byte: Option<u64>,
    #[serde(default)]
    pub created_at_utc: Option<String>,
}

/// Os comentários de uma mensagem do `show`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ShownComment {
    #[serde(default)]
    pub message: Option<u64>,
    #[serde(default)]
    pub comments: Option<String>,
}
