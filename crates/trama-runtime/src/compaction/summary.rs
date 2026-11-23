//! A compactação por resumo (H18), a dos providers sem compactação nativa: o modelo do turno
//! resume a conversa num texto de até 64 KiB, que abre os requests seguintes.

use std::fmt::Write as _;

use trama_core::external;
use trama_core::{
    CompactionContent, CompactionMethod, ContentBlock, Message, MessageId, Purpose, Role,
    StopReason, Turn,
};
use trama_llm::{Intent, Model, Outcome, Request};

use super::trigger::REQUEST_LIMIT_BYTES;
use super::{Billed, Compacted, Job, Method, Pending};
use crate::auxiliary;

/// O tamanho máximo do resumo.
pub const SUMMARY_LIMIT_BYTES: usize = 64 * 1024;

/// O limite de saída do pedido de resumo: o que cabe em 64 KiB, pela estimativa de 4 bytes por
/// token.
const SUMMARY_TOKENS: u32 = 16_384;

/// Quantos bytes de texto cabem, no pedido de resumo, em cada token da janela que sobra: menos que
/// os 4 da estimativa, para o texto da conversa caber com folga.
const BYTES_PER_TOKEN: u64 = 3;

const PROMPT_OVERHEAD: u64 = 4_096;

/// O que vem antes da conversa no pedido de resumo.
const INTRO: &str = "Below is the transcript of a working session between a person and a coding \
agent. It is being compacted so the work can continue in a fresh context window.";

/// O que marca o trecho da conversa que ficou fora do pedido de resumo por não caber.
const OMITTED: &str = "[… part of the conversation omitted to fit the context window …]";

/// O resumo pelo modelo do turno.
#[derive(Debug, Clone, Copy, Default)]
pub struct Summary;

impl Method for Summary {
    fn method(&self) -> CompactionMethod {
        CompactionMethod::Summary
    }

    fn billed(&self, turn: &Turn) -> Billed {
        Billed {
            purpose: Purpose::CompactionSummary,
            access_provider: turn.model.provider_id.clone(),
            model_provider: None,
            model: turn.model.model_id.clone(),
            in_turn: true,
        }
    }

    fn compact<'a>(&'a self, job: Job<'a>) -> Pending<'a> {
        Box::pin(summarize(job))
    }
}

async fn summarize(job: Job<'_>) -> Compacted {
    let output = job.model.max_output_tokens().min(SUMMARY_TOKENS);
    // As instruções dos hooks ocupam o lugar de parte da conversa.
    let instructed = job.instructions.map_or(0, str::len);
    let transcript = fitted(
        &transcript_text(job.messages),
        budget(&job.model.model, output).saturating_sub(instructed),
    );
    if transcript.is_empty() {
        return Compacted::Failed {
            message: "a janela do modelo não comporta a conversa no pedido de resumo".to_owned(),
            attempts: Vec::new(),
        };
    }
    let mut prompt = format!(
        "{INTRO}\n\n<transcript>\n{transcript}</transcript>\n\n{}",
        trama_llm::COMPACTION_PROMPT
    );
    if let Some(instructions) = job.instructions {
        let _ = write!(prompt, "\n\nAdditional instructions:\n{instructions}");
    }
    let message = Message {
        id: MessageId::new(),
        thread_id: job.turn.thread_id,
        turn_id: job.turn.id,
        seq: 0,
        role: Role::User,
        content: vec![ContentBlock::Text { text: prompt }],
        created_at: job.turn.started_at,
    };
    let mut request = Request::new(&job.turn.model.model_id, vec![message], output);
    request.thinking = job.model.model.thinking_off();
    request.intent = Intent::Summary;
    request.purpose = Purpose::CompactionSummary;
    request.thread = Some(job.turn.thread_id);
    let stream = job.model.provider.stream(request, job.cancel.clone());
    let (end, attempts) = auxiliary::drain(stream).await;
    let Some(end) = end else {
        return Compacted::Failed {
            message: "o pedido de resumo parou sem o fim".to_owned(),
            attempts,
        };
    };
    match end.outcome {
        Outcome::Completed {
            stop: StopReason::Refusal | StopReason::MaxTokens | StopReason::ToolUse,
        } => Compacted::Failed {
            message: "o modelo não concluiu o resumo".to_owned(),
            attempts,
        },
        Outcome::Completed { .. } => match summary(&end.content) {
            Some(text) => Compacted::Done {
                content: CompactionContent::Summary { text },
                attempts,
                unmeasured: false,
            },
            None => Compacted::Failed {
                message: "o modelo não escreveu o resumo".to_owned(),
                attempts,
            },
        },
        Outcome::Cancelled => Compacted::Cancelled { attempts },
        Outcome::Failed(failure) => Compacted::Failed {
            message: failure.api_error(),
            attempts,
        },
    }
}

/// Quantos bytes da conversa cabem no pedido de resumo: a janela útil que sobra depois do resumo,
/// a 3 bytes por token, e nunca mais que o limite do request.
fn budget(model: &Model, output: u32) -> usize {
    let ceiling = REQUEST_LIMIT_BYTES - SUMMARY_LIMIT_BYTES;
    model.context_window.map_or(ceiling, |window| {
        let input = if model.output_in_window {
            window.saturating_sub(u64::from(output))
        } else {
            window
        };
        let room = input
            .saturating_mul(BYTES_PER_TOKEN)
            .saturating_sub(PROMPT_OVERHEAD);
        usize::try_from(room).map_or(ceiling, |room| room.min(ceiling))
    })
}

/// A conversa em texto, mensagem por mensagem: o texto, as tool calls e os resultados. O
/// raciocínio fica de fora, e o conteúdo externo vira o texto que um provider leria.
fn transcript_text(messages: &[Message]) -> String {
    let mut text = String::new();
    for message in messages {
        let speaker = match message.role {
            Role::System => "system",
            Role::User => "person",
            Role::Assistant => "agent",
        };
        for block in external::as_text(&message.content).iter() {
            match block {
                ContentBlock::Text { text: said } => {
                    let _ = write!(text, "[{speaker}]\n{said}\n\n");
                }
                ContentBlock::ToolUse { name, input, .. } => {
                    let _ = write!(text, "[tool call {name}] {input}\n\n");
                }
                ContentBlock::ToolResult {
                    content, is_error, ..
                } => {
                    let label = if *is_error {
                        "tool error"
                    } else {
                        "tool result"
                    };
                    let _ = write!(text, "[{label}]\n{content}\n\n");
                }
                ContentBlock::Thinking(_)
                | ContentBlock::External(_)
                | ContentBlock::Hook(_)
                | ContentBlock::Settings(_)
                | ContentBlock::Cache(_) => {}
            }
        }
    }
    text
}

/// O texto em até `budget` bytes: inteiro quando cabe; senão, o primeiro quarto do orçamento do
/// começo, onde a tarefa foi pedida, e o resto do fim, onde o trabalho está.
pub fn fitted(text: &str, budget: usize) -> String {
    if text.chars().map(json_width).sum::<usize>() <= budget {
        return text.to_owned();
    }
    let Some(room) = budget.checked_sub(OMITTED.len() + 8) else {
        return text[..prefix(text, budget)].to_owned();
    };
    let head = prefix(text, room / 4);
    let used = text[..head].chars().map(json_width).sum::<usize>();
    let tail = suffix(text, room - used);
    format!("{}\n\n{OMITTED}\n\n{}", &text[..head], &text[tail..])
}

const fn json_width(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        _ => ch.len_utf8(),
    }
}

fn prefix(text: &str, mut budget: usize) -> usize {
    for (index, ch) in text.char_indices() {
        let Some(left) = budget.checked_sub(json_width(ch)) else {
            return index;
        };
        budget = left;
    }
    text.len()
}

fn suffix(text: &str, mut budget: usize) -> usize {
    let mut start = text.len();
    for (index, ch) in text.char_indices().rev() {
        let Some(left) = budget.checked_sub(json_width(ch)) else {
            break;
        };
        budget = left;
        start = index;
    }
    start
}

/// O resumo da resposta: o texto dentro de `<summary></summary>`, ou a resposta inteira sem as
/// marcas, cortado em 64 KiB. Sem texto, não há resumo.
fn summary(content: &[ContentBlock]) -> Option<String> {
    let reply: String = content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let inner = reply
        .split_once("<summary>")
        .map_or(reply.as_str(), |(_, rest)| {
            rest.split_once("</summary>")
                .map_or(rest, |(inner, _)| inner)
        })
        .trim();
    let cut = floor_boundary(inner, SUMMARY_LIMIT_BYTES);
    let summary = inner[..cut].trim_end();
    (!summary.is_empty()).then(|| summary.to_owned())
}

/// O maior limite de caractere em `text` até `index`.
fn floor_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}
