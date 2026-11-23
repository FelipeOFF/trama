//! Os eventos SSE da Messages API e a tradução deles em passos do stream.

use std::collections::{HashMap, VecDeque};

use serde::Deserialize;
use trama_core::{
    CacheWriteSplit, FailureCategory, NativeCompaction, Reasoning, StopReason, TokenUsage,
};

use crate::sse::SseEvent;
use crate::stream::{SseMapper, Step};
use crate::tool_use::ToolUses;
use crate::{Failure, StreamEvent};

/// Um evento da Messages API, pelo `type` do JSON. Um tipo novo cai em `Other` e é ignorado.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    MessageStart {
        message: MessageStart,
    },
    ContentBlockStart {
        index: usize,
        content_block: Block,
    },
    ContentBlockDelta {
        index: usize,
        delta: Delta,
    },
    ContentBlockStop {
        index: usize,
    },
    MessageDelta {
        delta: MessageDelta,
        #[serde(default)]
        usage: Option<Usage>,
    },
    MessageStop,
    Ping,
    Error {
        error: ApiError,
    },
    #[serde(other)]
    Other,
}

/// O erro que a API manda no evento `error` e no corpo de uma resposta de erro.
#[derive(Debug, Deserialize)]
pub(super) struct ApiError {
    /// O `error.type`, como `overloaded_error`.
    #[serde(rename = "type")]
    pub(super) kind: String,
    #[serde(default)]
    pub(super) message: String,
}

/// O erro da API no corpo de uma resposta de erro, quando o corpo tem a forma do evento `error`:
/// `{"type": "error", "error": {"type": …, "message": …}}`.
pub(super) fn api_error(body: &str) -> Option<ApiError> {
    match serde_json::from_str(body) {
        Ok(Event::Error { error }) => Some(error),
        _ => None,
    }
}

#[derive(Debug, Deserialize)]
struct MessageStart {
    id: String,
    #[serde(default)]
    usage: Option<Usage>,
}

/// O bloco como ele abre em `content_block_start`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Text {
        #[serde(default)]
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
        #[serde(default)]
        signature: String,
    },
    /// Raciocínio cifrado: chega inteiro na abertura, sem pedaços.
    RedactedThinking { data: String },
    /// O input vem depois, em `input_json_delta`; o `input` do início é sempre vazio.
    ToolUse { id: String, name: String },
    /// O resumo da compactação nativa, que chega inteiro num `compaction_delta`.
    Compaction {
        #[serde(default)]
        content: Option<String>,
    },
    #[serde(other)]
    Other,
}

/// O pedaço de um bloco em `content_block_delta`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Delta {
    #[serde(rename = "text_delta")]
    Text { text: String },
    #[serde(rename = "thinking_delta")]
    Thinking { thinking: String },
    #[serde(rename = "signature_delta")]
    Signature { signature: String },
    #[serde(rename = "input_json_delta")]
    InputJson { partial_json: String },
    #[serde(rename = "compaction_delta")]
    Compaction {
        #[serde(default)]
        content: Option<String>,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
struct MessageDelta {
    #[serde(default)]
    stop_reason: Option<String>,
}

/// O uso como a API manda: cada campo pode faltar ou vir `null`. Numa resposta com iterações, como
/// a da compactação nativa, o total é a soma de cada campo sobre elas.
#[derive(Debug, Deserialize)]
struct Usage {
    #[serde(flatten)]
    fields: UsageFields,
    #[serde(default)]
    iterations: Vec<UsageFields>,
}

/// Os campos do uso, como a API manda o de uma iteração da resposta, como a etapa de compactação,
/// e o da resposta inteira: cada um opcional, com o detalhe da gravação por TTL (J41).
#[derive(Debug, Default, Deserialize)]
struct UsageFields {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
    #[serde(default)]
    cache_creation: Option<CacheCreation>,
}

/// A gravação de cache dividida por TTL.
#[derive(Debug, Default, Deserialize)]
struct CacheCreation {
    #[serde(default)]
    ephemeral_5m_input_tokens: Option<u64>,
    #[serde(default)]
    ephemeral_1h_input_tokens: Option<u64>,
}

impl UsageFields {
    fn split(&self) -> Option<CacheWriteSplit> {
        self.cache_creation.as_ref().map(|ttl| CacheWriteSplit {
            five_minutes: ttl.ephemeral_5m_input_tokens.unwrap_or(0),
            one_hour: ttl.ephemeral_1h_input_tokens.unwrap_or(0),
        })
    }
}

/// Os campos do uso a aplicar; o que falta fica como estava.
struct Totals {
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    split: Option<CacheWriteSplit>,
}

impl Usage {
    /// Os campos a aplicar: os diretos, ou a soma saturada de cada um sobre as iterações quando
    /// elas vêm. Um campo ausente em todas fica ausente.
    fn totals(&self) -> Totals {
        if self.iterations.is_empty() {
            let fields = &self.fields;
            return Totals {
                input: fields.input_tokens,
                output: fields.output_tokens,
                cache_read: fields.cache_read_input_tokens,
                cache_write: fields.cache_creation_input_tokens,
                split: fields.split(),
            };
        }
        let sum = |field: fn(&UsageFields) -> Option<u64>| {
            self.iterations
                .iter()
                .filter_map(field)
                .reduce(u64::saturating_add)
        };
        let split = self
            .iterations
            .iter()
            .filter_map(UsageFields::split)
            .reduce(|a, b| CacheWriteSplit {
                five_minutes: a.five_minutes.saturating_add(b.five_minutes),
                one_hour: a.one_hour.saturating_add(b.one_hour),
            });
        Totals {
            input: sum(|iteration| iteration.input_tokens),
            output: sum(|iteration| iteration.output_tokens),
            cache_read: sum(|iteration| iteration.cache_read_input_tokens),
            cache_write: sum(|iteration| iteration.cache_creation_input_tokens),
            split,
        }
    }
}

/// O estado da tradução de uma resposta.
#[derive(Debug, Default)]
pub(super) struct Messages {
    usage: TokenUsage,
    stop: Option<StopReason>,
    /// Os blocos de raciocínio abertos, por índice: o texto e a assinatura até aqui.
    thinking: HashMap<usize, (String, String)>,
    /// Os blocos de compactação abertos, por índice, com o resumo quando ele já chegou.
    compactions: HashMap<usize, Option<String>>,
    tool_uses: ToolUses,
}

impl Messages {
    /// Junta o uso que chegou ao anterior. Os valores da API são cumulativos: cada campo que vem
    /// substitui o anterior, e o que falta ou vem `null` fica como estava (F12).
    fn usage(&mut self, usage: Usage, steps: &mut VecDeque<Step>) {
        let Totals {
            input,
            output,
            cache_read,
            cache_write,
            split,
        } = usage.totals();
        if split.is_some() {
            self.usage.cache_write_split = split;
        }
        let fields = [
            (input, &mut self.usage.input),
            (output, &mut self.usage.output),
            (cache_read, &mut self.usage.cache_read),
            (cache_write, &mut self.usage.cache_write),
        ];
        for (new, field) in fields {
            if let Some(new) = new {
                *field = new;
            }
        }
        steps.push_back(Step::Event(StreamEvent::Usage(self.usage)));
    }
}

impl SseMapper for Messages {
    fn map(&mut self, event: SseEvent, steps: &mut VecDeque<Step>) {
        let event: Event = match serde_json::from_str(&event.data) {
            Ok(event) => event,
            Err(error) => {
                steps.push_back(Step::Failed(Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("resposta ilegível da Anthropic: {error}"),
                )));
                return;
            }
        };
        match event {
            Event::MessageStart { message } => {
                steps.push_back(Step::Event(StreamEvent::MessageStart { id: message.id }));
                if let Some(usage) = message.usage {
                    self.usage(usage, steps);
                }
            }
            Event::ContentBlockStart {
                index,
                content_block,
            } => self.start_block(index, content_block, steps),
            Event::ContentBlockDelta { index, delta } => self.delta(index, delta, steps),
            Event::ContentBlockStop { index } => self.stop_block(index, steps),
            Event::MessageDelta { delta, usage } => {
                self.message_delta(delta.stop_reason, usage, steps);
            }
            Event::MessageStop => {
                steps.push_back(Step::Completed(self.stop.unwrap_or(StopReason::EndTurn)));
            }
            Event::Error { error } => {
                steps.push_back(Step::Failed(super::api_failure(None, error)));
            }
            Event::Ping | Event::Other => {}
        }
    }

    fn end_of_body(&mut self) -> Step {
        Step::Failed(Failure::new(
            FailureCategory::Network,
            None,
            "a resposta da Anthropic terminou antes do fim da mensagem",
        ))
    }
}

fn text_piece(index: usize, text: String, steps: &mut VecDeque<Step>) {
    if !text.is_empty() {
        steps.push_back(Step::Event(StreamEvent::Text { index, text }));
    }
}

fn thinking_piece(index: usize, text: String, steps: &mut VecDeque<Step>) {
    if !text.is_empty() {
        steps.push_back(Step::Event(StreamEvent::Thinking { index, text }));
    }
}

/// O motivo de parada da Messages API entre os cinco da D14 (F11).
///
/// `model_context_window_exceeded` é um limite de saída; `pause_turn` e motivos que a API venha a
/// criar contam como fim natural, como na referência.
fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "max_tokens" | "model_context_window_exceeded" => StopReason::MaxTokens,
        "tool_use" => StopReason::ToolUse,
        "stop_sequence" => StopReason::StopSequence,
        "refusal" => StopReason::Refusal,
        _ => StopReason::EndTurn,
    }
}

impl Messages {
    fn start_block(&mut self, index: usize, content_block: Block, steps: &mut VecDeque<Step>) {
        match content_block {
            Block::Text { text } => text_piece(index, text, steps),
            Block::Thinking {
                thinking,
                signature,
            } => {
                self.thinking.insert(index, (thinking.clone(), signature));
                thinking_piece(index, thinking, steps);
            }
            Block::RedactedThinking { data } => {
                let reasoning = Reasoning::AnthropicRedacted { data };
                steps.push_back(Step::Event(StreamEvent::ThinkingDone { index, reasoning }));
            }
            Block::ToolUse { id, name } => {
                steps.push_back(self.tool_uses.start(index, id, name));
            }
            Block::Compaction { content } => {
                self.compactions.insert(index, content);
            }
            Block::Other => {}
        }
    }
}

impl Messages {
    fn delta(&mut self, index: usize, delta: Delta, steps: &mut VecDeque<Step>) {
        match delta {
            Delta::Text { text } => text_piece(index, text, steps),
            Delta::Thinking { thinking } => {
                if let Some((whole, _)) = self.thinking.get_mut(&index) {
                    whole.push_str(&thinking);
                }
                thinking_piece(index, thinking, steps);
            }
            Delta::Signature { signature } => {
                if let Some((_, whole)) = self.thinking.get_mut(&index) {
                    *whole = signature;
                }
            }
            Delta::InputJson { partial_json } => {
                steps.extend(self.tool_uses.push(index, &partial_json));
            }
            Delta::Compaction { content } => {
                if let Some(summary) = self.compactions.get_mut(&index) {
                    *summary = content;
                }
            }
            Delta::Other => {}
        }
    }
}

impl Messages {
    fn stop_block(&mut self, index: usize, steps: &mut VecDeque<Step>) {
        steps.extend(self.tool_uses.finish(index));
        // Sem resumo, a API não compactou nada e ignora o bloco.
        if let Some(Some(content)) = self.compactions.remove(&index) {
            let native = NativeCompaction::Anthropic { content };
            steps.push_back(Step::Event(StreamEvent::Compacted { index, native }));
        }
        if let Some((thinking, signature)) = self.thinking.remove(&index) {
            // Sem assinatura, o raciocínio fica como os pedaços o montaram.
            if !signature.is_empty() {
                let reasoning = Reasoning::Anthropic {
                    thinking,
                    signature,
                };
                steps.push_back(Step::Event(StreamEvent::ThinkingDone { index, reasoning }));
            }
        }
    }
}

impl Messages {
    fn message_delta(
        &mut self,
        reason: Option<String>,
        usage: Option<Usage>,
        steps: &mut VecDeque<Step>,
    ) {
        if let Some(reason) = reason {
            self.stop = Some(stop_reason(&reason));
        }
        if let Some(usage) = usage {
            self.usage(usage, steps);
        }
    }
}
