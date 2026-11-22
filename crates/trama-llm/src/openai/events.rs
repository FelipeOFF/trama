//! Os eventos da Responses API e a tradução deles em passos do stream.
//!
//! O mapper lê o JSON de cada evento, sem saber se ele veio por SSE ou por WebSocket (F23).

use std::collections::{HashSet, VecDeque};

use serde::Deserialize;
use trama_core::{FailureCategory, NativeCompaction, Reasoning, StopReason, TokenUsage};

use super::failure::ApiError;
use crate::sse::SseEvent;
use crate::stream::{SseMapper, Step};
use crate::tool_use::ToolUses;
use crate::{Failure, StreamEvent};

/// Um evento da Responses API, pelo `type` do JSON. Um tipo novo cai em `Other` e é ignorado.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Event {
    #[serde(rename = "response.created")]
    Created { response: Response },
    #[serde(rename = "response.output_item.added")]
    OutputItemAdded { output_index: usize, item: Item },
    #[serde(rename = "response.output_item.done")]
    OutputItemDone { output_index: usize, item: Item },
    #[serde(rename = "response.function_call_arguments.delta")]
    FunctionCallArgumentsDelta { output_index: usize, delta: String },
    #[serde(rename = "response.custom_tool_call_input.delta")]
    CustomToolCallInputDelta { output_index: usize, delta: String },
    #[serde(rename = "response.output_text.delta")]
    OutputTextDelta { output_index: usize, delta: String },
    #[serde(rename = "response.refusal.delta")]
    RefusalDelta,
    #[serde(rename = "response.refusal.done")]
    RefusalDone,
    #[serde(rename = "response.reasoning_summary_part.added")]
    ReasoningSummaryPartAdded {
        output_index: usize,
        summary_index: usize,
    },
    #[serde(rename = "response.reasoning_summary_text.delta")]
    ReasoningSummaryTextDelta { output_index: usize, delta: String },
    #[serde(rename = "response.reasoning_text.delta")]
    ReasoningTextDelta { output_index: usize, delta: String },
    #[serde(rename = "response.completed")]
    Completed { response: Response },
    #[serde(rename = "response.incomplete")]
    Incomplete { response: Response },
    #[serde(rename = "response.failed")]
    Failed { response: Response },
    /// O erro no meio do stream: os campos na raiz ou, em alguns servidores, dentro de `error`.
    #[serde(rename = "error")]
    Error {
        #[serde(flatten)]
        fields: ApiError,
        #[serde(default)]
        error: Option<ApiError>,
    },
    #[serde(other)]
    Other,
}

/// Um item da saída, pelo `type`. Os tipos que o Trama não usa caem em `Other`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Item {
    Message {
        #[serde(default)]
        content: Vec<Part>,
    },
    Reasoning {
        id: String,
        #[serde(default)]
        summary: Vec<SummaryText>,
        #[serde(default)]
        encrypted_content: Option<String>,
    },
    FunctionCall {
        call_id: String,
        name: String,
        #[serde(default)]
        arguments: String,
    },
    /// A chamada de uma tool custom, de input livre: o input é texto, não JSON.
    CustomToolCall {
        call_id: String,
        name: String,
        #[serde(default)]
        input: String,
    },
    /// O resumo cifrado da compactação do servidor, que só vem no item final.
    Compaction {
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        encrypted_content: Option<String>,
    },
    #[serde(other)]
    Other,
}

/// Uma parte do conteúdo de uma mensagem; só a recusa interessa.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Part {
    Refusal,
    #[serde(other)]
    Other,
}

/// Uma parte do resumo do raciocínio.
#[derive(Debug, Deserialize)]
struct SummaryText {
    text: String,
}

/// A resposta como os eventos do ciclo dela a trazem.
#[derive(Debug, Deserialize)]
struct Response {
    id: String,
    #[serde(default)]
    error: Option<ApiError>,
    #[serde(default)]
    incomplete_details: Option<IncompleteDetails>,
    #[serde(default)]
    output: Vec<Item>,
    #[serde(default)]
    usage: Option<Usage>,
}

impl Response {
    /// Se alguma mensagem da saída é uma recusa.
    fn refused(&self) -> bool {
        self.output.iter().any(|item| match item {
            Item::Message { content } => content.iter().any(|part| matches!(part, Part::Refusal)),
            _ => false,
        })
    }
}

#[derive(Debug, Deserialize)]
struct IncompleteDetails {
    #[serde(default)]
    reason: Option<String>,
}

/// O uso como a API manda. A entrada inclui os tokens lidos e gravados no cache.
#[derive(Debug, Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    input_tokens_details: InputDetails,
    #[serde(default)]
    output_tokens: u64,
}

#[derive(Debug, Default, Deserialize)]
struct InputDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
    #[serde(default)]
    cache_write_tokens: Option<u64>,
}

impl Usage {
    /// O uso nos quatro campos da D27: a entrada sem o que o cache leu ou gravou, como na
    /// referência.
    fn tokens(&self) -> TokenUsage {
        let cache_read = self.input_tokens_details.cached_tokens.unwrap_or(0);
        let cache_write = self.input_tokens_details.cache_write_tokens.unwrap_or(0);
        TokenUsage {
            input: self
                .input_tokens
                .saturating_sub(cache_read)
                .saturating_sub(cache_write),
            output: self.output_tokens,
            cache_read,
            cache_write,
            // Sem o detalhe por TTL: o runtime atribui ao TTL pedido (J41).
            cache_write_split: None,
        }
    }
}

/// O estado da tradução de uma resposta.
///
/// O índice de cada bloco é o `output_index` do item: um item é um bloco, e as partes de texto de
/// uma mensagem se juntam no mesmo bloco.
#[derive(Debug, Default)]
pub(super) struct Responses {
    /// O motivo de parada que os eventos já gravaram.
    stop: Option<StopReason>,
    tool_uses: ToolUses,
    /// As chamadas abertas que já receberam pedaços de argumentos.
    with_arguments: HashSet<usize>,
}

impl Responses {
    /// Os passos que um evento produz, a partir do JSON dele.
    pub(super) fn event(&mut self, data: &str, steps: &mut VecDeque<Step>) {
        let event: Event = match serde_json::from_str(data) {
            Ok(event) => event,
            Err(error) => {
                steps.push_back(Step::Failed(Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("resposta ilegível da OpenAI: {error}"),
                )));
                return;
            }
        };
        match event {
            Event::Created { response } => {
                steps.push_back(Step::Event(StreamEvent::MessageStart { id: response.id }));
            }
            Event::OutputItemAdded { output_index, item } => {
                self.item_added(output_index, item, steps);
            }
            Event::FunctionCallArgumentsDelta {
                output_index,
                delta,
            }
            | Event::CustomToolCallInputDelta {
                output_index,
                delta,
            } => self.arguments(output_index, &delta, steps),
            Event::OutputItemDone { output_index, item } => {
                self.item_done(output_index, item, steps);
            }
            Event::OutputTextDelta {
                output_index,
                delta,
            } => {
                if !delta.is_empty() {
                    steps.push_back(Step::Event(StreamEvent::Text {
                        index: output_index,
                        text: delta,
                    }));
                }
            }
            Event::ReasoningSummaryPartAdded {
                output_index,
                summary_index,
            } => {
                // As partes do resumo ficam separadas por um parágrafo no texto que se forma.
                if summary_index > 0 {
                    thinking_piece(output_index, PART_BREAK.to_owned(), steps);
                }
            }
            Event::ReasoningSummaryTextDelta {
                output_index,
                delta,
            }
            | Event::ReasoningTextDelta {
                output_index,
                delta,
            } => thinking_piece(output_index, delta, steps),
            event => self.response_event(event, steps),
        }
    }

    /// Abre a chamada de um item que começa, com o input que ele já traz.
    fn item_added(&mut self, output_index: usize, item: Item, steps: &mut VecDeque<Step>) {
        let (start, input) = match item {
            Item::FunctionCall {
                call_id,
                name,
                arguments,
            } => (self.tool_uses.start(output_index, call_id, name), arguments),
            Item::CustomToolCall {
                call_id,
                name,
                input,
            } => (
                self.tool_uses.start_text(output_index, call_id, name),
                input,
            ),
            _ => return,
        };
        steps.push_back(start);
        self.arguments(output_index, &input, steps);
    }

    /// As chamadas que vieram só na saída final, sem eventos no stream.
    fn calls_from_output(&mut self, output: Vec<Item>, steps: &mut VecDeque<Step>) {
        for (index, item) in output.into_iter().enumerate() {
            if matches!(
                item,
                Item::FunctionCall { .. } | Item::CustomToolCall { .. }
            ) {
                self.item_added(index, item, steps);
                steps.extend(self.tool_uses.finish(index));
                self.with_arguments.remove(&index);
                self.stop = Some(StopReason::ToolUse);
            }
        }
    }

    /// Junta um pedaço aos argumentos da chamada do item `index`.
    fn arguments(&mut self, index: usize, piece: &str, steps: &mut VecDeque<Step>) {
        if piece.is_empty() {
            return;
        }
        self.with_arguments.insert(index);
        steps.extend(self.tool_uses.push(index, piece));
    }
}

/// O fim da resposta: o uso, quando veio, e o motivo de parada.
fn end(reported: Option<Usage>, stop: StopReason, steps: &mut VecDeque<Step>) {
    usage(reported, steps);
    steps.push_back(Step::Completed(stop));
}

/// O uso da resposta, quando ela informou um.
fn usage(reported: Option<Usage>, steps: &mut VecDeque<Step>) {
    if let Some(reported) = reported {
        steps.push_back(Step::Event(StreamEvent::Usage(reported.tokens())));
    }
}

/// O que separa as partes do resumo do raciocínio no texto.
const PART_BREAK: &str = "\n\n";

fn thinking_piece(index: usize, text: String, steps: &mut VecDeque<Step>) {
    if !text.is_empty() {
        steps.push_back(Step::Event(StreamEvent::Thinking { index, text }));
    }
}

/// O raciocínio final de um item `reasoning`: com o raciocínio cifrado, o bloco da Responses, que
/// volta no request seguinte; sem ele, só o resumo, que não volta.
fn reasoning_done(
    index: usize,
    id: String,
    summary: Vec<SummaryText>,
    encrypted_content: Option<String>,
    steps: &mut VecDeque<Step>,
) {
    let summary: Vec<String> = summary.into_iter().map(|part| part.text).collect();
    let reasoning = match encrypted_content {
        Some(encrypted_content) => Reasoning::Responses {
            id,
            encrypted_content,
            summary,
        },
        None if summary.is_empty() => return,
        None => Reasoning::Plain {
            thinking: summary.join(PART_BREAK),
        },
    };
    steps.push_back(Step::Event(StreamEvent::ThinkingDone { index, reasoning }));
}

impl SseMapper for Responses {
    fn map(&mut self, event: SseEvent, steps: &mut VecDeque<Step>) {
        self.event(&event.data, steps);
    }

    fn end_of_body(&mut self) -> Step {
        Step::Failed(Failure::new(
            FailureCategory::Network,
            None,
            "a resposta da OpenAI terminou antes do fim da resposta",
        ))
    }
}

impl Responses {
    fn item_done(&mut self, output_index: usize, item: Item, steps: &mut VecDeque<Step>) {
        match item {
            Item::Reasoning {
                id,
                summary,
                encrypted_content,
            } => reasoning_done(output_index, id, summary, encrypted_content, steps),
            Item::FunctionCall {
                arguments: input, ..
            }
            | Item::CustomToolCall { input, .. } => {
                // Sem pedaços no caminho, os argumentos vêm só no item final.
                if !self.with_arguments.remove(&output_index) {
                    steps.extend(self.tool_uses.push(output_index, &input));
                }
                if let Some(step) = self.tool_uses.finish(output_index) {
                    steps.push_back(step);
                    self.stop = Some(StopReason::ToolUse);
                }
            }
            Item::Compaction {
                id,
                encrypted_content: Some(encrypted_content),
            } => {
                let native = NativeCompaction::Responses {
                    id,
                    encrypted_content,
                };
                steps.push_back(Step::Event(StreamEvent::Compacted {
                    index: output_index,
                    native,
                }));
            }
            Item::Compaction { .. } | Item::Message { .. } | Item::Other => {}
        }
    }
}

impl Responses {
    fn response_event(&mut self, event: Event, steps: &mut VecDeque<Step>) {
        match event {
            Event::RefusalDelta | Event::RefusalDone => self.stop = Some(StopReason::Refusal),
            Event::Completed { response } => {
                if response.refused() {
                    self.stop = Some(StopReason::Refusal);
                } else if self.stop.is_none() {
                    self.calls_from_output(response.output, steps);
                }
                let stop = self.stop.unwrap_or(StopReason::EndTurn);
                end(response.usage, stop, steps);
            }
            Event::Incomplete { response } => self.incomplete(response, steps),
            Event::Failed { response } => failed(response, steps),
            Event::Error { fields, error } => {
                steps.push_back(Step::Failed(error.unwrap_or(fields).into_failure()));
            }
            _ => {}
        }
    }
}

impl Responses {
    fn incomplete(&self, response: Response, steps: &mut VecDeque<Step>) {
        let reason = response
            .incomplete_details
            .as_ref()
            .and_then(|details| details.reason.as_deref());
        // Só o limite de tokens vira `max_tokens`, e a recusa vence todo o resto (F22).
        let stop = match reason {
            Some("max_output_tokens" | "max_tokens") => StopReason::MaxTokens,
            Some("content_filter") => StopReason::Refusal,
            _ if response.refused() => StopReason::Refusal,
            _ => self.stop.unwrap_or(StopReason::EndTurn),
        };
        end(response.usage, stop, steps);
    }
}

fn failed(response: Response, steps: &mut VecDeque<Step>) {
    usage(response.usage, steps);
    let failure = match response.error {
        Some(error) => error.into_failure(),
        None => Failure::new(
            FailureCategory::Unknown,
            None,
            "a resposta da OpenAI falhou sem dizer por quê",
        ),
    };
    steps.push_back(Step::Failed(failure));
}
