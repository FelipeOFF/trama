//! Os pedaços SSE do `streamGenerateContent` e a tradução deles em passos do stream.
//!
//! Cada evento SSE traz um `GenerateContentResponse` inteiro, com as partes novas da resposta.
//! Não há evento final: a resposta acaba quando o corpo fecha, depois do `finishReason`.

use std::collections::VecDeque;

use serde::Deserialize;
use serde_json::{Map, Value};
use trama_core::{FailureCategory, Reasoning, StopReason, TokenUsage};

use crate::sse::SseEvent;
use crate::stream::{SseMapper, Step};
use crate::tool_use::ToolUses;
use crate::{Failure, StreamEvent};

/// Um pedaço da resposta.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    #[serde(default)]
    candidates: Vec<Candidate>,
    #[serde(default)]
    usage_metadata: Option<UsageMetadata>,
    #[serde(default)]
    response_id: Option<String>,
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageMetadata {
    #[serde(default)]
    prompt_token_count: u64,
    #[serde(default)]
    candidates_token_count: u64,
}

/// O estado da tradução de uma resposta.
///
/// O índice dos blocos é do Trama: a API não numera as partes. Pedaços seguidos de texto, ou de
/// pensamento, sem assinatura vão para o mesmo bloco. Uma parte com `thoughtSignature` fica num
/// bloco só dela e não se junta às vizinhas, porque a assinatura volta na mesma parte.
#[derive(Debug, Default)]
pub(super) struct GenerateContent {
    started: bool,
    usage: Option<TokenUsage>,
    stop: Option<StopReason>,
    /// O próximo índice livre.
    next: usize,
    /// O bloco que ainda recebe pedaços.
    open: Option<(Open, usize)>,
    tool_uses: ToolUses,
    /// Se a resposta chamou alguma tool.
    called: bool,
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
        self.called = true;
        let index = self.new_block();
        let id = call.id.unwrap_or_else(|| format!("call_{index}"));
        let args = call.args.unwrap_or_else(|| Value::Object(Map::new()));
        steps.push_back(self.tool_uses.start(index, id, call.name));
        steps.extend(self.tool_uses.push(index, &args.to_string()));
        steps.extend(self.tool_uses.finish(index));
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
        if !self.started {
            self.started = true;
            let id = response.response_id.unwrap_or_default();
            steps.push_back(Step::Event(StreamEvent::MessageStart { id }));
        }
        for candidate in response.candidates.into_iter().take(1) {
            for part in candidate
                .content
                .into_iter()
                .flat_map(|content| content.parts)
            {
                self.part(part, steps);
            }
            if let Some(reason) = candidate.finish_reason {
                self.stop = Some(stop_reason(&reason, self.called));
            }
        }
        if let Some(usage) = response.usage_metadata {
            let usage = TokenUsage {
                input: usage.prompt_token_count,
                output: usage.candidates_token_count,
                ..TokenUsage::default()
            };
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

/// O motivo de parada do Gemini entre os cinco da D14.
fn stop_reason(_reason: &str, called: bool) -> StopReason {
    if called {
        StopReason::ToolUse
    } else {
        StopReason::EndTurn
    }
}
