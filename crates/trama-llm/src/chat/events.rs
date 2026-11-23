//! Os pedaços da Chat Completions e a tradução deles em passos do stream.

use std::collections::VecDeque;

use serde::Deserialize;
use serde_json::Value;
use trama_core::{FailureCategory, StopReason, TokenUsage};

use crate::openai::failure::ApiError;
use crate::sse::SseEvent;
use crate::stream::{SseMapper, Step};
use crate::tool_use::ToolUses;
use crate::{Failure, StreamEvent, failure};

/// O que fecha o stream depois do último pedaço.
const DONE: &str = "[DONE]";

/// Um pedaço da resposta. Os campos podem faltar ou vir `null`.
#[derive(Debug, Deserialize)]
struct Chunk {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    choices: Option<Vec<Choice>>,
    #[serde(default)]
    usage: Option<Usage>,
    /// O erro no meio do stream, no lugar das escolhas.
    #[serde(default)]
    error: Option<ApiError>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Option<Delta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    /// O raciocínio no `DeepSeek`, no LM Studio e no vLLM.
    #[serde(default)]
    reasoning_content: Option<String>,
    /// O raciocínio no `OpenRouter` e no Ollama.
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ToolCallChunk>>,
}

/// Os blocos que recebem pedaços de texto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Text,
    Thinking,
}

/// Um pedaço de uma tool call. Só o primeiro de cada chamada traz o id e o nome.
#[derive(Debug, Deserialize)]
struct ToolCallChunk {
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<FunctionChunk>,
}

#[derive(Debug, Deserialize)]
struct FunctionChunk {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

/// O uso como a API manda. A entrada inclui os tokens lidos e gravados no cache.
#[derive(Debug, Deserialize)]
struct Usage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    prompt_tokens_details: Option<PromptDetails>,
}

#[derive(Debug, Deserialize)]
struct PromptDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
    #[serde(default)]
    cache_write_tokens: Option<u64>,
}

impl Usage {
    /// O uso nos quatro campos da D27: a entrada sem o que o cache leu ou gravou, como na
    /// referência.
    fn tokens(&self) -> TokenUsage {
        let details = self.prompt_tokens_details.as_ref();
        let cache_read = details.and_then(|d| d.cached_tokens).unwrap_or(0);
        let cache_write = details.and_then(|d| d.cache_write_tokens).unwrap_or(0);
        TokenUsage {
            input: self
                .prompt_tokens
                .saturating_sub(cache_read)
                .saturating_sub(cache_write),
            output: self.completion_tokens,
            cache_read,
            cache_write,
            // Sem o detalhe por TTL: o runtime atribui ao TTL pedido (J41).
            cache_write_split: None,
        }
    }
}

/// O estado da tradução de uma resposta.
///
/// A API não numera os blocos: cada bloco ganha o próximo índice da mensagem quando abre. Um
/// pedaço de texto ou de raciocínio continua o bloco aberto do mesmo tipo e abre um novo depois
/// de outro tipo de pedaço; cada tool call é um bloco.
#[derive(Debug)]
pub(super) struct Chat {
    /// O nome do provider, para as mensagens de falha.
    provider: String,
    started: bool,
    next_block: usize,
    /// O bloco de texto ou de raciocínio que está recebendo pedaços.
    open: Option<(Piece, usize)>,
    /// As tool calls abertas, na ordem em que abriram: o índice da API e o bloco.
    calls: Vec<(Option<usize>, usize)>,
    tool_uses: ToolUses,
    /// O motivo de parada do `finish_reason`. O uso ainda vem depois dele.
    stop: Option<StopReason>,
}

impl Chat {
    pub(super) fn new(provider: String) -> Self {
        Self {
            provider,
            started: false,
            next_block: 0,
            open: None,
            calls: Vec::new(),
            tool_uses: ToolUses::default(),
            stop: None,
        }
    }

    /// O índice do próximo bloco da mensagem.
    const fn open_block(&mut self) -> usize {
        let index = self.next_block;
        self.next_block += 1;
        index
    }

    fn piece(&mut self, piece: Piece, text: String, steps: &mut VecDeque<Step>) {
        if text.is_empty() {
            return;
        }
        let index = match self.open {
            Some((open, index)) if open == piece => index,
            _ => {
                let index = self.open_block();
                self.open = Some((piece, index));
                index
            }
        };
        let event = match piece {
            Piece::Text => StreamEvent::Text { index, text },
            Piece::Thinking => StreamEvent::Thinking { index, text },
        };
        steps.push_back(Step::Event(event));
    }

    /// Um pedaço de tool call: abre a chamada no primeiro pedaço do índice e junta os argumentos.
    ///
    /// Um pedaço sem índice vai para a única chamada aberta, ou abre uma quando não há nenhuma.
    /// Com mais de uma aberta, não há como saber de qual ele é, e a resposta falha.
    fn tool_call(&mut self, chunk: ToolCallChunk, steps: &mut VecDeque<Step>) {
        let open = match chunk.index {
            Some(index) => self
                .calls
                .iter()
                .find(|(api, _)| *api == Some(index))
                .map(|&(_, block)| block),
            None => match self.calls.as_slice() {
                [] => None,
                [(_, block)] => Some(*block),
                calls => {
                    steps.push_back(Step::Failed(Failure::new(
                        FailureCategory::Internal,
                        None,
                        format!(
                            "{} mandou um pedaço de tool call sem índice com {} chamadas abertas",
                            self.provider,
                            calls.len()
                        ),
                    )));
                    return;
                }
            },
        };
        let (name, arguments) = chunk
            .function
            .map(|function| (function.name, function.arguments))
            .unwrap_or_default();
        let block = if let Some(block) = open {
            block
        } else {
            let block = self.open_block();
            self.open = None;
            self.calls.push((chunk.index, block));
            let (id, name) = (chunk.id.unwrap_or_default(), name.unwrap_or_default());
            steps.push_back(self.tool_uses.start(block, id, name));
            block
        };
        if let Some(arguments) = arguments {
            steps.extend(self.tool_uses.push(block, &arguments));
        }
    }

    /// O `finish_reason`: as chamadas abertas fecham juntas, na ordem dos blocos, com o input final
    /// lido como JSON, qualquer que seja o motivo (F14).
    fn finish(&mut self, reason: &str, steps: &mut VecDeque<Step>) {
        steps.extend(self.tool_uses.finish_all());
        self.calls.clear();
        self.stop = Some(stop_reason(reason));
    }

    fn chunk(&mut self, data: &str, steps: &mut VecDeque<Step>) {
        let chunk: Chunk = match serde_json::from_str(data) {
            Ok(chunk) => chunk,
            Err(error) => {
                steps.push_back(Step::Failed(Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("resposta ilegível de {}: {error}", self.provider),
                )));
                return;
            }
        };
        if let Some(error) = chunk.error {
            steps.push_back(Step::Failed(stream_error(error)));
            return;
        }
        if !self.started
            && let Some(id) = chunk.id.filter(|id| !id.is_empty())
        {
            self.started = true;
            steps.push_back(Step::Event(StreamEvent::MessageStart { id }));
        }
        for choice in chunk.choices.unwrap_or_default() {
            if let Some(delta) = choice.delta {
                // Há servidores que mandam o mesmo pedaço nos dois campos: vale um só.
                let thinking = delta
                    .reasoning_content
                    .filter(|thinking| !thinking.is_empty())
                    .or(delta.reasoning);
                if let Some(thinking) = thinking {
                    self.piece(Piece::Thinking, thinking, steps);
                }
                if let Some(text) = delta.content {
                    self.piece(Piece::Text, text, steps);
                }
                for call in delta.tool_calls.unwrap_or_default() {
                    self.tool_call(call, steps);
                }
            }
            if let Some(reason) = choice.finish_reason {
                self.finish(&reason, steps);
            }
        }
        if let Some(usage) = chunk.usage {
            steps.push_back(Step::Event(StreamEvent::Usage(usage.tokens())));
        }
    }
}

/// A falha de um erro no meio do stream: pelo `code` e pelo `type`, como na `OpenAI`. O `OpenRouter`
/// manda o `code` como o status HTTP do erro, que então classifica a falha.
fn stream_error(error: ApiError) -> Failure {
    let status = error
        .code
        .as_ref()
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .filter(|code| (400..=599).contains(code));
    let mut failure = error.into_failure();
    if failure.category == FailureCategory::Unknown
        && let Some(status) = status
    {
        failure.category = failure::from_http_status(status, &failure.message);
        failure.status = Some(status);
    }
    failure
}

/// O motivo de parada de um `finish_reason`, como na referência (F22).
fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "tool_calls" => StopReason::ToolUse,
        "length" => StopReason::MaxTokens,
        _ => StopReason::EndTurn,
    }
}

impl SseMapper for Chat {
    fn map(&mut self, event: SseEvent, steps: &mut VecDeque<Step>) {
        if event.data.trim() == DONE {
            steps.push_back(Step::Completed(self.stop.unwrap_or(StopReason::EndTurn)));
        } else {
            self.chunk(&event.data, steps);
        }
    }

    /// Sem o `[DONE]`, a resposta vale se o `finish_reason` já veio.
    fn end_of_body(&mut self) -> Step {
        match self.stop {
            Some(stop) => Step::Completed(stop),
            None => Step::Failed(Failure::new(
                FailureCategory::Network,
                None,
                format!(
                    "a resposta de {} terminou antes do fim da resposta",
                    self.provider
                ),
            )),
        }
    }
}
