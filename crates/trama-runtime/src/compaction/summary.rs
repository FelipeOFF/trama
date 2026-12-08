//! A compactação por resumo (H18), a dos providers sem compactação nativa: o modelo do turno
//! resume a conversa num texto de até 64 KiB, que abre os requests seguintes.
//!
//! Com o cache quente, o pedido continua a conversa da rodada, com o mesmo prefixo e o marcador
//! de cache, e o pedido de resumo numa mensagem final (J35); senão, ele leva o transcript em texto
//! numa mensagem só, cortado para caber e sem marcador.

use std::fmt::Write as _;

use trama_core::external;
use trama_core::{
    CompactionContent, CompactionMethod, ContentBlock, Message, MessageId, Purpose, Role,
    StopReason, Turn,
};
use trama_llm::{Model, Outcome, Request};

use super::trigger::REQUEST_LIMIT_BYTES;
use super::{Billed, Compacted, Job, Measured, Method, Pending, Size};
use crate::auxiliary;
use crate::usage::Attempts;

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

/// Quanto cabe no pedido de resumo: a janela útil do modelo e, com a
/// [`super::settings::AVOID_LONG_CONTEXT_SETTING`], o limiar de contexto longo do preço (J42).
#[derive(Debug, Clone, Copy)]
pub struct Room {
    pub usable: Option<u64>,
    pub long_context: Option<u64>,
}

/// O pedido de resumo que continua a conversa do request da rodada (J35): o mesmo system, as
/// mesmas tools, as mesmas mensagens, o mesmo raciocínio e o mesmo cache, mais uma mensagem final
/// com o pedido de resumo e as instruções dos hooks. `None` quando ele não cabe na janela útil,
/// passa do limite de tamanho ou passaria do limiar de contexto longo, que a compactação existe
/// para evitar (J42).
pub fn continued(
    round: &Request,
    turn: &Turn,
    instructions: Option<&str>,
    room: Room,
) -> Option<Request> {
    let mut request = round.clone();
    request.messages.push(asking(
        turn,
        prompt(trama_llm::COMPACTION_PROMPT, instructions),
    ));
    request.purpose = Purpose::CompactionSummary;
    request.retry_attempts = 0;
    request.compact_at = None;
    let size = Size::of(&request);
    let below = room
        .long_context
        .is_none_or(|threshold| size.tokens <= threshold);
    (!size.oversized && size.fits(room.usable) && below).then_some(request)
}

/// O pedido com as instruções dos hooks, quando há.
fn prompt(asked: &str, instructions: Option<&str>) -> String {
    let mut prompt = asked.to_owned();
    if let Some(instructions) = instructions {
        let _ = write!(prompt, "\n\nAdditional instructions:\n{instructions}");
    }
    prompt
}

/// A mensagem da pessoa com o pedido de resumo.
fn asking(turn: &Turn, text: String) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: turn.thread_id,
        turn_id: turn.id,
        seq: 0,
        role: Role::User,
        content: vec![ContentBlock::Text { text }],
        created_at: turn.started_at,
    }
}

/// O pedido de resumo com o transcript em texto numa mensagem só, cortado para caber e sem
/// marcador; `None` quando a janela não comporta nada da conversa.
fn transcript_request(job: &Job<'_>) -> Option<Request> {
    let output = job.model.max_output_tokens().min(SUMMARY_TOKENS);
    // As instruções dos hooks ocupam o lugar de parte da conversa.
    let instructed = job.instructions.map_or(0, str::len);
    let transcript = fitted(
        &transcript_text(job.messages),
        budget(&job.model.model, output, job.long_context).saturating_sub(instructed),
    );
    if transcript.is_empty() {
        return None;
    }
    let asked = format!(
        "{INTRO}\n\n<transcript>\n{transcript}</transcript>\n\n{}",
        trama_llm::COMPACTION_PROMPT
    );
    let message = asking(job.turn, prompt(&asked, job.instructions));
    let mut request = Request::new(&job.turn.model.model_id, vec![message], output);
    request.thinking = job.model.model.thinking_off();
    request.purpose = Purpose::CompactionSummary;
    request.thread = Some(job.turn.thread_id);
    Some(request)
}

async fn summarize(mut job: Job<'_>) -> Compacted {
    let Some(request) = job.conversation.take().or_else(|| transcript_request(&job)) else {
        return Compacted::Failed {
            message: "a janela do modelo não comporta a conversa no pedido de resumo".to_owned(),
            attempts: Attempts::default(),
        };
    };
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
                measured: Measured::Yes,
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
/// e nunca acima do limiar de contexto longo quando ele vem, a 3 bytes por token, e nunca mais que
/// o limite do request.
fn budget(model: &Model, output: u32, long_context: Option<u64>) -> usize {
    let ceiling = REQUEST_LIMIT_BYTES - SUMMARY_LIMIT_BYTES;
    let window = model.context_window.map(|window| {
        if model.output_in_window {
            window.saturating_sub(u64::from(output))
        } else {
            window
        }
    });
    let input = match (window, long_context) {
        (Some(window), Some(threshold)) => Some(window.min(threshold)),
        (window, threshold) => window.or(threshold),
    };
    input.map_or(ceiling, |input| {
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
                ContentBlock::Attachment(attachment) => {
                    let said = attachment.as_inline_text();
                    let _ = write!(text, "[{speaker}]\n{said}\n\n");
                }
                ContentBlock::Comments(comments) => {
                    let said = comments.as_model_text();
                    let _ = write!(text, "[{speaker}]\n{said}\n\n");
                }
                ContentBlock::Image(_) => {
                    let _ = write!(text, "[{speaker}]\n[image]\n\n");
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
                | ContentBlock::Cache(_)
                | ContentBlock::Machine(_) => {}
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
