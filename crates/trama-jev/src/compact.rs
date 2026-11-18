//! A compactação: as perguntas por call, os lotes que cabem num request, a decisão por limiar e
//! a reconstrução do transcript.

use std::collections::HashMap;
use std::future::Future;
use std::time::Instant;

use futures_util::future::try_join_all;

use crate::js::{self, num};
use crate::{
    CallAction, CallAnswer, CallDecision, CompactOptions, CompactResult, CompactStats,
    CompactionState, DecisionReason, JevError, JevQuestion, JevQuestions, JevResponse, Message,
    ResolvedOptions, ToolCall, ToolResult, ToolUse, collect_tool_calls, estimate_tokens, fit_state,
    noul_answer, questions_value,
};

/// Os padrões da lib.
pub const DEFAULT_OPTIONS: ResolvedOptions = ResolvedOptions {
    goal: String::new(),
    keep_threshold: 0.5,
    preserve_recent_messages: 6.0,
    max_state_tokens: 25_000.0,
    max_request_tokens: 30_000.0,
    truncate_head_chars: 300.0,
};

/// Os tokens que o envelope do request (`model`, os nomes das chaves) soma ao estado e às
/// perguntas.
const REQUEST_OVERHEAD_TOKENS: f64 = 20.0;
/// O resultado curto demais para valer o corte: até a cabeça mais esta folga fica inteiro.
const TRUNCATE_SLACK: f64 = 120.0;

/// Quem responde às perguntas do Jev: o [`JevClient`](crate::JevClient) ou um adaptador de quem
/// chama.
pub trait JevAsker: Sync {
    fn ask(
        &self,
        state: &CompactionState,
        questions: &JevQuestions,
    ) -> impl Future<Output = Result<JevResponse, JevError>> + Send;
}

fn finite(value: Option<f64>, fallback: f64) -> f64 {
    value.filter(|x| x.is_finite()).unwrap_or(fallback)
}

/// Aplica os padrões às opções. O `+ 0.0` troca o `-0` do `floor` pelo `0` do `Math.max`.
pub fn resolve_options(options: &CompactOptions) -> ResolvedOptions {
    let d = DEFAULT_OPTIONS;
    ResolvedOptions {
        goal: options.goal.clone().unwrap_or_default(),
        keep_threshold: finite(options.keep_threshold, d.keep_threshold),
        preserve_recent_messages: finite(
            options.preserve_recent_messages,
            d.preserve_recent_messages,
        )
        .floor()
        .max(0.0)
            + 0.0,
        max_state_tokens: finite(options.max_state_tokens, d.max_state_tokens).max(1.0),
        max_request_tokens: finite(options.max_request_tokens, d.max_request_tokens).max(1.0),
        truncate_head_chars: finite(options.truncate_head_chars, d.truncate_head_chars)
            .floor()
            .max(0.0)
            + 0.0,
    }
}

/// As duas perguntas `noul` sobre uma call: manter a call, manter o resultado.
pub fn questions_for(call: &ToolCall) -> JevQuestions {
    let (id, tool) = (&call.id, &call.tool);
    JevQuestions::from([
        (
            format!("call_{id}"),
            JevQuestion::Noul {
                instructions: format!(
                    "Tool call {id} ({tool}) should stay in the history: knowing this call was made, with its input, still matters for what the assistant does next"
                ),
            },
        ),
        (
            format!("result_{id}"),
            JevQuestion::Noul {
                instructions: format!(
                    "The full output of tool call {id} ({tool}, {} chars) should stay in the history verbatim: the assistant still needs its contents and re-running the tool would not do",
                    js::number(call.result_chars)
                ),
            },
        ),
    ])
}

/// Divide as calls candidatas em lotes cujas perguntas, com o estado sempre inteiro, cabem num
/// request.
pub fn batch_calls<'a>(
    calls: impl IntoIterator<Item = &'a ToolCall>,
    state_tokens: f64,
    options: &ResolvedOptions,
) -> Result<Vec<Vec<&'a ToolCall>>, JevError> {
    let budget = options.max_request_tokens - state_tokens - REQUEST_OVERHEAD_TOKENS;
    let mut batches = Vec::new();
    let mut current: Vec<&ToolCall> = Vec::new();
    let mut current_tokens = 0;
    for call in calls {
        let tokens = estimate_tokens(&js::stringify(&questions_value(&questions_for(call))));
        if !current.is_empty() && num(current_tokens + tokens) > budget {
            batches.push(std::mem::take(&mut current));
            current_tokens = 0;
        }
        if current.is_empty() && num(tokens) > budget {
            return Err(JevError::NoRoomForQuestions {
                state_tokens,
                limit: options.max_request_tokens,
            });
        }
        current.push(call);
        current_tokens += tokens;
    }
    if !current.is_empty() {
        batches.push(current);
    }
    Ok(batches)
}

/// A ação sobre uma call pelas probabilidades: o resultado fica se passar do limiar; senão, a
/// call fica sem o resultado se ela passar; senão, as duas saem. Call fixa sempre fica.
pub fn decide_call(call: &ToolCall, answer: CallAnswer, options: &ResolvedOptions) -> CallDecision {
    let (action, reason) = if call.pinned {
        (CallAction::Keep, DecisionReason::Pinned)
    } else if answer.keep_result >= options.keep_threshold {
        (CallAction::Keep, DecisionReason::Kept)
    } else if answer.keep_call >= options.keep_threshold {
        (CallAction::DropResult, DecisionReason::ResultDropped)
    } else {
        (CallAction::DropCall, DecisionReason::CallDropped)
    };
    CallDecision {
        id: call.id.clone(),
        tool: call.tool.clone(),
        keep_call: answer.keep_call,
        keep_result: answer.keep_result,
        action,
        reason,
    }
}

async fn ask_batch<A: JevAsker>(
    asker: &A,
    state: &CompactionState,
    batch: &[&ToolCall],
) -> Result<Vec<(String, CallAnswer)>, JevError> {
    let questions: JevQuestions = batch.iter().flat_map(|call| questions_for(call)).collect();
    let response = asker.ask(state, &questions).await?;
    let answers = response.answers();
    batch
        .iter()
        .map(|call| {
            let keep_call = noul_answer(answers, &format!("call_{}", call.id))?;
            let keep_result = noul_answer(answers, &format!("result_{}", call.id))?;
            Ok((
                call.id.clone(),
                CallAnswer {
                    keep_call,
                    keep_result,
                },
            ))
        })
        .collect()
}

fn truncated_result_text(text: &str, is_error: bool, head_chars: f64) -> String {
    let len = num(js::len(text));
    if len <= head_chars + TRUNCATE_SLACK {
        return text.to_owned();
    }
    let head = if head_chars > 0.0 {
        format!("{}\n", js::head(text, head_chars))
    } else {
        String::new()
    };
    format!(
        "{head}[fast-jev-compaction truncated {} chars of this tool result{}; re-run the tool if needed]",
        js::number(len - head_chars),
        if is_error { " (error)" } else { "" }
    )
}

/// As ações que mudam alguma coisa, pelo `tool_use_id`.
fn actions_by_use(decisions: &[CallDecision], calls: &[ToolCall]) -> HashMap<String, CallAction> {
    let by_id: HashMap<&str, &ToolCall> =
        calls.iter().map(|call| (call.id.as_str(), call)).collect();
    let mut actions = HashMap::new();
    for decision in decisions {
        if let Some(call) = by_id.get(decision.id.as_str())
            && decision.action != CallAction::Keep
        {
            actions.insert(call.tool_use_id.clone(), decision.action);
        }
    }
    actions
}

/// O `tool_use` com o resultado truncado, ou `None` quando o corte não muda nada.
fn truncated_use(tool: &ToolUse, head_chars: f64) -> Option<ToolUse> {
    let current = tool.text.as_deref().unwrap_or_default();
    let text = truncated_result_text(current, tool.is_error.unwrap_or(false), head_chars);
    (text != current).then(|| ToolUse {
        tool_use_id: tool.tool_use_id.clone(),
        tool: tool.tool.clone(),
        input: tool.input.clone(),
        text: Some(text),
        is_error: (tool.is_error == Some(true)).then_some(true),
    })
}

fn truncated_result(result: &ToolResult, head_chars: f64) -> Option<ToolResult> {
    let text = truncated_result_text(&result.text, result.is_error.unwrap_or(false), head_chars);
    (text != result.text).then(|| ToolResult {
        tool_use_id: result.tool_use_id.clone(),
        text,
        is_error: result.is_error,
    })
}

/// Aplica a ação de cada bloco: tira os da call removida e trunca os do resultado removido.
/// Devolve os blocos que ficam e se algum mudou.
fn apply<T: Clone>(
    blocks: &[T],
    id: impl Fn(&T) -> &str,
    actions: &HashMap<String, CallAction>,
    truncated: impl Fn(&T) -> Option<T>,
) -> (Vec<T>, bool) {
    let mut changed = false;
    let mut kept = Vec::with_capacity(blocks.len());
    for block in blocks {
        match actions.get(id(block)) {
            Some(CallAction::DropCall) => changed = true,
            Some(CallAction::DropResult) => match truncated(block) {
                Some(copy) => {
                    changed = true;
                    kept.push(copy);
                }
                None => kept.push(block.clone()),
            },
            _ => kept.push(block.clone()),
        }
    }
    (kept, changed)
}

/// Remonta a conversa pelas decisões.
///
/// A call removida sai junto com o resultado; o resultado removido guarda uma cabeça curta e
/// uma nota. A mensagem que perde todo o conteúdo sai, e a que nenhuma decisão mudou fica como
/// entrou. Nenhum resultado fica sem a sua call.
pub fn apply_decisions(
    messages: &[Message],
    decisions: &[CallDecision],
    calls: &[ToolCall],
    head_chars: f64,
) -> Vec<Message> {
    let actions = actions_by_use(decisions, calls);
    let mut kept = Vec::with_capacity(messages.len());
    for message in messages {
        let (tool_uses, uses_changed) = apply(
            &message.tool_uses,
            |tool| tool.tool_use_id.as_str(),
            &actions,
            |tool| truncated_use(tool, head_chars),
        );
        let (tool_results, results_changed) = apply(
            message.results(),
            |result| result.tool_use_id.as_str(),
            &actions,
            |result| truncated_result(result, head_chars),
        );
        if !uses_changed && !results_changed {
            kept.push(message.clone());
            continue;
        }
        if js::is_blank(&message.text) && tool_uses.is_empty() && tool_results.is_empty() {
            continue;
        }
        kept.push(Message {
            role: message.role,
            text: message.text.clone(),
            tool_uses,
            tool_results: (!tool_results.is_empty()).then_some(tool_results),
        });
    }
    kept
}

/// Os caracteres de texto, de entrada de tool e de resultado que a mensagem carrega.
pub fn message_chars(message: &Message) -> usize {
    js::len(&message.text)
        + message
            .tool_uses
            .iter()
            .map(|tool| js::len(&js::stringify(&tool.input)))
            .sum::<usize>()
        + message
            .results()
            .iter()
            .map(|result| js::len(&result.text))
            .sum::<usize>()
}

/// A fração dos caracteres que saiu; 0 quando não havia nada.
pub fn reduction_ratio(chars_before: f64, chars_after: f64) -> f64 {
    if chars_before == 0.0 {
        0.0
    } else {
        (chars_before - chars_after) / chars_before
    }
}

fn count(decisions: &[CallDecision], reason: DecisionReason) -> usize {
    decisions
        .iter()
        .filter(|decision| decision.reason == reason)
        .count()
}

/// O que os requests ao Jev produziram: o tamanho e o estágio do estado, os lotes e as
/// respostas por call.
#[derive(Default)]
struct Asked {
    tokens: usize,
    stage: Option<crate::StateStage>,
    requests: usize,
    answers: HashMap<String, CallAnswer>,
}

async fn ask_jev<A: JevAsker>(
    messages: &[Message],
    calls: &[ToolCall],
    asker: &A,
    options: &ResolvedOptions,
) -> Result<Asked, JevError> {
    if calls.iter().all(|call| call.pinned) {
        return Ok(Asked::default());
    }
    let fitted = fit_state(messages, calls, options)?;
    let batches = batch_calls(
        calls.iter().filter(|call| !call.pinned),
        num(fitted.tokens),
        options,
    )?;
    let answered = try_join_all(
        batches
            .iter()
            .map(|batch| ask_batch(asker, &fitted.state, batch)),
    )
    .await?;
    Ok(Asked {
        tokens: fitted.tokens,
        stage: Some(fitted.stage),
        requests: batches.len(),
        answers: answered.into_iter().flatten().collect(),
    })
}

/// Compacta o transcript pelas respostas do Jev.
///
/// Para cada tool call fora da primeira mensagem e das mais novas, o Jev diz se a call e o
/// resultado dela precisam ficar. O histórico inteiro (sem os resultados e ajustado a
/// `max_state_tokens`) vai como estado em cada lote de perguntas, e os lotes vão juntos. Falha
/// quando o Jev falha ou o histórico não cabe; quem chama decide se cai para outro método.
pub async fn compact<A: JevAsker>(
    messages: &[Message],
    asker: &A,
    options: &CompactOptions,
) -> Result<CompactResult, JevError> {
    let started = Instant::now();
    let resolved = resolve_options(options);
    let calls = collect_tool_calls(messages, resolved.preserve_recent_messages);
    let chars_before = messages.iter().map(message_chars).sum();
    let asked = ask_jev(messages, &calls, asker, &resolved).await?;
    let keep_all = CallAnswer {
        keep_call: 1.0,
        keep_result: 1.0,
    };
    let decisions: Vec<CallDecision> = calls
        .iter()
        .map(|call| {
            decide_call(
                call,
                asked.answers.get(&call.id).copied().unwrap_or(keep_all),
                &resolved,
            )
        })
        .collect();
    let kept = apply_decisions(messages, &decisions, &calls, resolved.truncate_head_chars);
    let stats = CompactStats {
        messages_before: messages.len(),
        messages_after: kept.len(),
        chars_before,
        chars_after: kept.iter().map(message_chars).sum(),
        calls: calls.len(),
        kept: count(&decisions, DecisionReason::Kept),
        results_dropped: count(&decisions, DecisionReason::ResultDropped),
        calls_dropped: count(&decisions, DecisionReason::CallDropped),
        pinned: count(&decisions, DecisionReason::Pinned),
        state_tokens: asked.tokens,
        state_stage: asked.stage,
        requests: asked.requests,
        ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    };
    Ok(CompactResult {
        messages: kept,
        decisions,
        stats,
    })
}
