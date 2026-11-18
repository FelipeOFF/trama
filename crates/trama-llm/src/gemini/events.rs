//! Os pedaços SSE do `streamGenerateContent` e a tradução deles em passos do stream.
//!
//! Cada evento SSE traz um `GenerateContentResponse` inteiro, com as partes novas da resposta.
//! Não há evento final: a resposta acaba quando o corpo fecha, depois do `finishReason`.

use std::collections::VecDeque;
use std::hash::{BuildHasher, RandomState};

use serde::Deserialize;
use serde_json::{Map, Value};
use trama_core::{FailureCategory, Reasoning, StopReason, TokenUsage};

use crate::sse::SseEvent;
use crate::stream::{SseMapper, Step};
use crate::tool_use::ToolUses;
use crate::{Failure, StreamEvent, failure};

/// O erro da API, no formato `google.rpc.Status`, no corpo de uma resposta de erro. O código gRPC
/// (`status`) não muda a categoria, como na referência.
#[derive(Debug, Deserialize)]
pub(super) struct ApiError {
    /// O status HTTP do erro, que no meio do stream não vem na resposta.
    #[serde(default)]
    code: Option<u16>,
    #[serde(default)]
    message: String,
    #[serde(default)]
    details: Vec<ErrorDetail>,
}

/// Um item de `error.details`; só o `reason` do `ErrorInfo` interessa.
#[derive(Debug, Deserialize)]
struct ErrorDetail {
    #[serde(default)]
    reason: Option<String>,
}

/// O `reason` do `ErrorInfo` de uma chave recusada.
const API_KEY_INVALID: &str = "API_KEY_INVALID";

/// O começo da mensagem de uma chave recusada.
const KEY_NOT_VALID: &str = "API key not valid.";

/// A falha de um erro da API, como na referência (F08): a chave inválida num 400 é
/// `Authentication`, e o resto segue o status HTTP, com a mensagem do erro. O código gRPC não
/// muda a categoria.
///
/// `status` é o da resposta; no meio do stream não há, e vale o `code` do erro.
pub(super) fn api_failure(status: Option<u16>, error: ApiError) -> Failure {
    let rejected = error
        .details
        .iter()
        .any(|detail| detail.reason.as_deref() == Some(API_KEY_INVALID));
    let code = status.or(error.code).unwrap_or(0);
    Failure::new(
        category(code, &error.message, rejected),
        status,
        error.message,
    )
}

/// A falha de um corpo de erro que não é JSON, pelo status e pelo texto cru.
pub(super) fn unreadable_failure(status: u16, body: String) -> Failure {
    Failure::new(category(status, &body, false), Some(status), body)
}

fn category(status: u16, message: &str, key_rejected: bool) -> FailureCategory {
    if status == 400 && (key_rejected || message.starts_with(KEY_NOT_VALID)) {
        FailureCategory::Authentication
    } else {
        failure::from_http_status(status, message)
    }
}

#[derive(Debug, Deserialize)]
struct Envelope {
    error: ApiError,
}

/// O erro da API no corpo de uma resposta de erro, quando o corpo tem a forma
/// `{"error": {"code", "message", "status"}}`.
pub(super) fn api_error(body: &str) -> Option<ApiError> {
    serde_json::from_str::<Envelope>(body)
        .ok()
        .map(|envelope| envelope.error)
}

/// Um pedaço da resposta.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    #[serde(default)]
    candidates: Vec<Candidate>,
    #[serde(default)]
    prompt_feedback: Option<PromptFeedback>,
    #[serde(default)]
    usage_metadata: Option<UsageMetadata>,
    #[serde(default)]
    response_id: Option<String>,
    /// O erro que a API manda no lugar da resposta, no meio do stream.
    #[serde(default)]
    error: Option<ApiError>,
}

/// Por que o prompt foi barrado, quando foi.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptFeedback {
    #[serde(default)]
    block_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    #[serde(default)]
    content: Option<Content>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Content {
    #[serde(default)]
    parts: Vec<Part>,
}

/// Uma parte do conteúdo. Os tipos que o Trama não usa (imagem, código executável) ficam de fora.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    #[serde(default)]
    text: Option<String>,
    /// Se o texto é o resumo do pensamento do modelo.
    #[serde(default)]
    thought: bool,
    /// O dado opaco que volta na mesma parte, no request seguinte.
    #[serde(default)]
    thought_signature: Option<String>,
    #[serde(default)]
    function_call: Option<FunctionCall>,
}

/// Uma chamada de tool, que chega inteira numa parte.
#[derive(Debug, Deserialize)]
struct FunctionCall {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    args: Option<Value>,
}

/// O uso como a API manda: cada contador pode faltar.
#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageMetadata {
    /// O prompt inteiro, com a parte que veio do cache.
    #[serde(default)]
    prompt_token_count: Option<u64>,
    #[serde(default)]
    cached_content_token_count: Option<u64>,
    #[serde(default)]
    candidates_token_count: Option<u64>,
    #[serde(default)]
    thoughts_token_count: Option<u64>,
}

impl UsageMetadata {
    /// Junta o uso que chegou ao anterior: cada contador que vem substitui o anterior, e o que
    /// falta fica como estava (F12).
    fn update(&mut self, new: UsageMetadata) {
        let fields = [
            (new.prompt_token_count, &mut self.prompt_token_count),
            (
                new.cached_content_token_count,
                &mut self.cached_content_token_count,
            ),
            (new.candidates_token_count, &mut self.candidates_token_count),
            (new.thoughts_token_count, &mut self.thoughts_token_count),
        ];
        for (new, field) in fields {
            if new.is_some() {
                *field = new;
            }
        }
    }

    /// O uso nos quatro campos da D27: a entrada sem o que veio do cache, e a saída com o
    /// pensamento, que a API cobra como saída. O Gemini não informa gravação no cache.
    fn usage(self) -> TokenUsage {
        let prompt = self.prompt_token_count.unwrap_or(0);
        let cached = self.cached_content_token_count.unwrap_or(0);
        TokenUsage {
            input: prompt.saturating_sub(cached),
            output: self.candidates_token_count.unwrap_or(0)
                + self.thoughts_token_count.unwrap_or(0),
            cache_read: cached,
            cache_write: 0,
        }
    }
}

/// O estado da tradução de uma resposta.
///
/// O índice dos blocos é do Trama: a API não numera as partes. Pedaços seguidos de texto, ou de
/// pensamento, sem assinatura vão para o mesmo bloco. Uma parte com `thoughtSignature` fica num
/// bloco só dela e não se junta às vizinhas, porque a assinatura volta na mesma parte.
#[derive(Debug, Default)]
pub(super) struct GenerateContent {
    started: bool,
    /// O `responseId` da API.
    response_id: Option<String>,
    /// Os contadores até aqui e o último uso emitido.
    counters: UsageMetadata,
    usage: Option<TokenUsage>,
    stop: Option<StopReason>,
    /// O próximo índice livre.
    next: usize,
    /// O bloco que ainda recebe pedaços.
    open: Option<(Open, usize)>,
    tool_uses: ToolUses,
}

/// O tipo do bloco que ainda recebe pedaços.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Text,
    Thought,
}

impl GenerateContent {
    /// Um índice novo, fechando o bloco que recebia pedaços.
    fn new_block(&mut self) -> usize {
        self.open = None;
        let index = self.next;
        self.next += 1;
        index
    }

    /// O índice do bloco aberto de `kind`, ou de um novo.
    fn continued(&mut self, kind: Open) -> usize {
        match self.open {
            Some((open, index)) if open == kind => index,
            _ => {
                let index = self.new_block();
                self.open = Some((kind, index));
                index
            }
        }
    }

    /// Os passos de uma parte.
    ///
    /// A assinatura de uma parte que não é pensamento vira um [`Reasoning::Gemini`] sem texto,
    /// logo antes do bloco da parte; numa parte de texto vazio, fica sozinho.
    fn part(&mut self, part: Part, steps: &mut VecDeque<Step>) {
        let signature = part
            .thought_signature
            .filter(|signature| !signature.is_empty());
        if let Some(call) = part.function_call {
            if let Some(signature) = signature {
                self.signature(signature, steps);
            }
            self.function_call(call, steps);
            return;
        }
        let text = part.text.unwrap_or_default();
        match (part.thought, signature) {
            (true, None) => {
                if !text.is_empty() {
                    let index = self.continued(Open::Thought);
                    steps.push_back(Step::Event(StreamEvent::Thinking { index, text }));
                }
            }
            (true, Some(signature)) => {
                let index = self.new_block();
                if !text.is_empty() {
                    let text = text.clone();
                    steps.push_back(Step::Event(StreamEvent::Thinking { index, text }));
                }
                let reasoning = Reasoning::Gemini {
                    thinking: text,
                    signature,
                };
                steps.push_back(Step::Event(StreamEvent::ThinkingDone { index, reasoning }));
            }
            (false, None) => {
                if !text.is_empty() {
                    let index = self.continued(Open::Text);
                    steps.push_back(Step::Event(StreamEvent::Text { index, text }));
                }
            }
            (false, Some(signature)) => {
                self.signature(signature, steps);
                if !text.is_empty() {
                    let index = self.new_block();
                    steps.push_back(Step::Event(StreamEvent::Text { index, text }));
                }
            }
        }
    }

    /// Os passos de uma chamada, que chega com o input inteiro.
    fn function_call(&mut self, call: FunctionCall, steps: &mut VecDeque<Step>) {
        let index = self.new_block();
        let id = call
            .id
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| format!("{}-{index}", self.response_id()));
        let args = call.args.unwrap_or_else(|| Value::Object(Map::new()));
        steps.push_back(self.tool_uses.start(index, id, call.name));
        steps.extend(self.tool_uses.push(index, &args.to_string()));
        steps.extend(self.tool_uses.finish(index));
    }

    /// O id da resposta, que dá o começo do id de uma chamada que veio sem um. Sem o
    /// `responseId` da API, é sorteado, para não repetir o de outra resposta da thread.
    fn response_id(&mut self) -> &str {
        self.response_id.get_or_insert_with(|| {
            let bits = RandomState::new().hash_one(self.next);
            format!("{bits:016x}")
        })
    }

    /// O bloco da assinatura de uma parte que não é pensamento.
    fn signature(&mut self, signature: String, steps: &mut VecDeque<Step>) {
        let index = self.new_block();
        let reasoning = Reasoning::Gemini {
            thinking: String::new(),
            signature,
        };
        steps.push_back(Step::Event(StreamEvent::ThinkingDone { index, reasoning }));
    }
}

impl SseMapper for GenerateContent {
    fn map(&mut self, event: SseEvent, steps: &mut VecDeque<Step>) {
        let response: Response = match serde_json::from_str(&event.data) {
            Ok(response) => response,
            Err(error) => {
                steps.push_back(Step::Failed(Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("resposta ilegível do Gemini: {error}"),
                )));
                return;
            }
        };
        if let Some(error) = response.error {
            steps.push_back(Step::Failed(api_failure(None, error)));
            return;
        }
        if !self.started {
            self.started = true;
            let id = response.response_id.unwrap_or_default();
            if !id.is_empty() {
                self.response_id = Some(id.clone());
            }
            steps.push_back(Step::Event(StreamEvent::MessageStart { id }));
        }
        let blocked = response
            .prompt_feedback
            .and_then(|feedback| feedback.block_reason)
            .is_some();
        if blocked {
            // O prompt foi barrado: os candidates não contam, como na referência.
            self.stop.get_or_insert(StopReason::Refusal);
        } else if let Some(candidate) = response.candidates.into_iter().next() {
            let mut called = false;
            for part in candidate
                .content
                .into_iter()
                .flat_map(|content| content.parts)
            {
                called |= part.function_call.is_some();
                self.part(part, steps);
            }
            // A API manda `STOP` também quando chama tools.
            let stop = if called {
                Some(StopReason::ToolUse)
            } else {
                candidate.finish_reason.as_deref().map(stop_reason)
            };
            if let Some(stop) = stop {
                // O primeiro motivo vale, como na referência.
                self.stop.get_or_insert(stop);
            }
        }
        if let Some(counters) = response.usage_metadata {
            self.counters.update(counters);
            let usage = self.counters.usage();
            if self.usage != Some(usage) {
                self.usage = Some(usage);
                steps.push_back(Step::Event(StreamEvent::Usage(usage)));
            }
        }
    }

    fn end_of_body(&mut self) -> Step {
        match self.stop {
            Some(stop) => Step::Completed(stop),
            None => Step::Failed(Failure::new(
                FailureCategory::Network,
                None,
                "a resposta do Gemini terminou antes do motivo de parada",
            )),
        }
    }
}

/// O motivo de parada de um `finishReason` entre os cinco da D14, como na referência: os bloqueios
/// e os erros de geração são recusa, e um motivo desconhecido é fim natural.
fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "MAX_TOKENS" => StopReason::MaxTokens,
        "SAFETY"
        | "RECITATION"
        | "LANGUAGE"
        | "OTHER"
        | "BLOCKLIST"
        | "PROHIBITED_CONTENT"
        | "SPII"
        | "MALFORMED_FUNCTION_CALL"
        | "IMAGE_SAFETY"
        | "IMAGE_PROHIBITED_CONTENT"
        | "IMAGE_OTHER"
        | "NO_IMAGE"
        | "IMAGE_RECITATION"
        | "UNEXPECTED_TOOL_CALL"
        | "TOO_MANY_TOOL_CALLS"
        | "MISSING_THOUGHT_SIGNATURE"
        | "MALFORMED_RESPONSE" => StopReason::Refusal,
        _ => StopReason::EndTurn,
    }
}
