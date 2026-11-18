//! O estado que o Jev lê: as calls pareadas, a estimativa de tokens sem tokenizer e o
//! encolhimento em estágios até o estado caber.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::js::{self, num};
use crate::{
    CompactionState, FittedState, HistoryCalls, HistoryEntry, HistoryToolCall, JevError, Message,
    ResolvedOptions, Role, StateStage, ToolCall,
};

/// O `context` de todo estado, o mesmo texto da lib.
pub const STATE_CONTEXT: &str = "A coding assistant conversation is being compacted to free context. `history` is the whole conversation so far, oldest first; tool outputs are replaced by a short `result` note and long texts may be abridged. Each question asks whether one tool call, or the full output of that call, still needs to stay in the history verbatim. Whatever is not kept is deleted permanently, but the assistant can always re-run a tool or re-read a file.";

/// Os tetos sucessivos da entrada serializada de cada call, com o estágio que cada um atende.
const INPUT_STAGES: [(f64, StateStage); 3] = [
    (1000.0, StateStage::Full),
    (200.0, StateStage::Inputs200),
    (60.0, StateStage::Inputs60),
];
const COMPACT_INPUT_CHARS: f64 = 60.0;
const VALUE_CHARS: f64 = 200.0;
const TEXT_HEAD: usize = 400;
const TEXT_TAIL: usize = 150;
const GOAL_CHARS: f64 = 500.0;

/// Uma sequência de letras ou de dígitos ASCII, que o estimador cobra inteira.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Run {
    Letters,
    Digits,
}

const fn run_of(unit: u16) -> Option<Run> {
    match unit {
        0x41..=0x5A | 0x61..=0x7A => Some(Run::Letters),
        0x30..=0x39 => Some(Run::Digits),
        _ => None,
    }
}

fn run_tokens(run: Run, length: usize) -> f64 {
    match run {
        Run::Letters => 1.0 + num((length - 1) / 6),
        Run::Digits => num(length) / 2.0,
    }
}

/// Estima tokens sem tokenizer.
///
/// Uma palavra custa um token a cada seis letras, um dígito meio token e qualquer outro símbolo
/// nove décimos, contados em unidades UTF-16 como o regex sem `u` da lib. A lib calibrou a conta
/// contra o uso que o Jev informa, onde ela fica de 2% a 18% acima.
pub fn estimate_tokens(text: &str) -> usize {
    let mut tokens = 0.0;
    let mut run: Option<(Run, usize)> = None;
    for unit in text.encode_utf16() {
        let next = run_of(unit);
        if let (Some((current, length)), Some(next)) = (&mut run, next)
            && *current == next
        {
            *length += 1;
            continue;
        }
        if let Some((current, length)) = run.take() {
            tokens += run_tokens(current, length);
        }
        if next.is_some() {
            run = next.map(|next| (next, 1));
        } else if !char::from_u32(u32::from(unit)).is_some_and(js::is_space) {
            tokens += 0.9;
        }
    }
    if let Some((current, length)) = run {
        tokens += run_tokens(current, length);
    }
    js::ceil(tokens)
}

/// Corta `text` em `limit` unidades UTF-16, com `…` no lugar do que saiu. A metade de um par
/// substituto que sobra do corte vira U+FFFD; [`truncate_units`] a guarda.
pub fn truncate(text: &str, limit: f64) -> String {
    if num(js::len(text)) <= limit {
        return text.to_owned();
    }
    let mut out = js::head(text, (limit - 1.0).max(0.0));
    out.push('…');
    out
}

/// [`truncate`] em unidades UTF-16, como a lib: a metade de um par cortado fica.
pub fn truncate_units(units: &[u16], limit: f64) -> Vec<u16> {
    if num(units.len()) <= limit {
        return units.to_vec();
    }
    let end = js::slice_index((limit - 1.0).max(0.0), units.len());
    let mut out = units[..end].to_vec();
    out.push(0x2026);
    out
}

/// A cabeça e a cauda de um texto acima de `TEXT_HEAD + TEXT_TAIL + 40` unidades.
fn abridge(text: &str) -> String {
    let len = js::len(text);
    format!(
        "{}\n[… {} chars omitted …]\n{}",
        js::head(text, num(TEXT_HEAD)),
        len - TEXT_HEAD - TEXT_TAIL,
        js::tail(text, TEXT_TAIL)
    )
}

/// Se a mensagem `index` de `total` é fixa: a primeira e as `preserve_recent_messages` mais novas.
pub fn is_pinned(index: f64, total: f64, preserve_recent_messages: f64) -> bool {
    index == 0.0 || index >= total - preserve_recent_messages
}

/// Pareia cada `tool_use` com o seu `tool_result` pelo `tool_use_id`. Uma call sem resultado
/// não é candidata: ainda não há o que tirar.
pub fn collect_tool_calls(messages: &[Message], preserve_recent_messages: f64) -> Vec<ToolCall> {
    let mut results = HashMap::new();
    for (index, message) in messages.iter().enumerate() {
        for result in message.results() {
            results.insert(result.tool_use_id.as_str(), (index, result));
        }
    }
    let total = num(messages.len());
    let pinned = |index| is_pinned(num(index), total, preserve_recent_messages);
    let mut calls = Vec::new();
    for (call_index, message) in messages.iter().enumerate() {
        for tool in &message.tool_uses {
            let Some(&(result_index, result)) = results.get(tool.tool_use_id.as_str()) else {
                continue;
            };
            calls.push(ToolCall {
                id: format!("t{}", calls.len() + 1),
                tool_use_id: tool.tool_use_id.clone(),
                tool: tool.tool.clone(),
                input: tool.input.clone(),
                call_index: num(call_index),
                result_index: num(result_index),
                result_chars: num(js::len(&result.text)),
                is_error: result.is_error.unwrap_or(false),
                pinned: pinned(call_index) || pinned(result_index),
            });
        }
    }
    calls
}

fn input_text(input: &Value, limit: f64) -> String {
    truncate(&js::stringify(input), limit)
}

const fn outcome(call: &ToolCall) -> &'static str {
    if call.is_error { "error" } else { "ok" }
}

fn result_note(call: &ToolCall) -> String {
    format!(
        "{}, {} chars (omitted)",
        outcome(call),
        js::number(call.result_chars)
    )
}

/// As entradas de `Object.entries`; `None` para `null`, que o JS recusa.
fn entries(input: &Value) -> Option<Vec<(String, Value)>> {
    Some(match input {
        Value::Null => return None,
        Value::Bool(_) | Value::Number(_) => Vec::new(),
        Value::String(text) => text
            .encode_utf16()
            .enumerate()
            .map(|(i, unit)| {
                (
                    i.to_string(),
                    Value::String(String::from_utf16_lossy(&[unit])),
                )
            })
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, item)| (i.to_string(), item.clone()))
            .collect(),
        Value::Object(map) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
    })
}

/// Uma call numa linha, para quando a forma estruturada custa demais.
fn compact_call(call: &ToolCall) -> Result<String, JevError> {
    let pairs = entries(&call.input).ok_or_else(|| JevError::InvalidToolInput {
        id: call.id.clone(),
    })?;
    let input = pairs
        .into_iter()
        .map(|(key, value)| {
            let text = match value {
                Value::String(text) => text,
                other => {
                    let single = Map::from_iter([(key.clone(), other)]);
                    input_text(&Value::Object(single), VALUE_CHARS)
                }
            };
            format!("{key}={}", js::collapse_spaces(&text))
        })
        .collect::<Vec<_>>()
        .join(" ");
    Ok(format!(
        "{} {} {} → {} {}ch",
        call.id,
        call.tool,
        truncate(&input, COMPACT_INPUT_CHARS),
        outcome(call),
        js::number(call.result_chars)
    ))
}

/// As calls de cada mensagem, pelo índice da mensagem com o `tool_use`.
fn calls_by_message(calls: &[ToolCall]) -> HashMap<usize, Vec<&ToolCall>> {
    let mut by_message: HashMap<usize, Vec<&ToolCall>> = HashMap::new();
    for call in calls {
        if let Some(index) = js::array_index(call.call_index) {
            by_message.entry(index).or_default().push(call);
        }
    }
    by_message
}

fn history_entries(
    messages: &[Message],
    calls: &[ToolCall],
    input_chars: f64,
) -> Vec<HistoryEntry> {
    let by_message = calls_by_message(calls);
    let mut entries = Vec::new();
    for (i, message) in messages.iter().enumerate() {
        let tool_calls: Vec<HistoryToolCall> = by_message
            .get(&i)
            .map(|own| {
                own.iter()
                    .map(|call| HistoryToolCall {
                        id: call.id.clone(),
                        tool: call.tool.clone(),
                        input: input_text(&call.input, input_chars),
                        result: result_note(call),
                    })
                    .collect()
            })
            .unwrap_or_default();
        if js::is_blank(&message.text) && tool_calls.is_empty() {
            continue;
        }
        entries.push(HistoryEntry {
            i,
            role: message.role,
            text: message.text.clone(),
            tool_calls: (!tool_calls.is_empty()).then_some(HistoryCalls::Calls(tool_calls)),
        });
    }
    entries
}

/// Os três últimos prompts da pessoa, como `goal` padrão.
pub fn goal_from_messages(messages: &[Message]) -> String {
    let prompts: Vec<&Message> = messages
        .iter()
        .filter(|message| {
            message.role == Role::User
                && !js::is_blank(&message.text)
                && message.results().is_empty()
        })
        .collect();
    prompts[prompts.len().saturating_sub(3)..]
        .iter()
        .map(|message| truncate(&message.text, GOAL_CHARS))
        .collect::<Vec<_>>()
        .join("\n")
}

fn entry_tokens(entry: &HistoryEntry) -> usize {
    estimate_tokens(&js::stringify(&Value::from(entry))) + 1
}

/// O histórico em ajuste, com o custo de cada entrada e o total, que é sempre o custo do
/// estado vazio mais a soma das entradas.
struct Fitter<'a> {
    messages: &'a [Message],
    calls: &'a [ToolCall],
    options: &'a ResolvedOptions,
    goal: String,
    base: usize,
    history: Vec<HistoryEntry>,
    per_entry: Vec<usize>,
    tokens: usize,
}

impl<'a> Fitter<'a> {
    fn new(messages: &'a [Message], calls: &'a [ToolCall], options: &'a ResolvedOptions) -> Self {
        let goal = if options.goal.is_empty() {
            goal_from_messages(messages)
        } else {
            options.goal.clone()
        };
        let empty = state_of(goal.clone(), Vec::new());
        let base = estimate_tokens(&js::stringify(&Value::from(&empty)));
        Self {
            messages,
            calls,
            options,
            goal,
            base,
            history: Vec::new(),
            per_entry: Vec::new(),
            tokens: base,
        }
    }

    fn fits(&self) -> bool {
        num(self.tokens) <= self.options.max_state_tokens
    }

    fn pinned(&self, entry: &HistoryEntry) -> bool {
        is_pinned(
            num(entry.i),
            num(self.messages.len()),
            self.options.preserve_recent_messages,
        )
    }

    fn recount(&mut self) {
        self.per_entry = self.history.iter().map(entry_tokens).collect();
        self.tokens = self.base + self.per_entry.iter().sum::<usize>();
    }

    fn rebuild(&mut self, input_chars: f64) {
        self.history = history_entries(self.messages, self.calls, input_chars);
        self.recount();
    }

    fn shrink(&mut self, index: usize, change: impl FnOnce(&mut HistoryEntry)) {
        change(&mut self.history[index]);
        let now = entry_tokens(&self.history[index]);
        self.tokens = self.tokens - self.per_entry[index] + now;
        self.per_entry[index] = now;
    }

    /// Os índices do histórico: os não fixos primeiro, os fixos por último.
    fn order(&self) -> Vec<usize> {
        let (loose, pinned): (Vec<usize>, Vec<usize>) =
            (0..self.history.len()).partition(|&index| !self.pinned(&self.history[index]));
        loose.into_iter().chain(pinned).collect()
    }

    fn abridge_texts(&mut self, order: &[usize]) -> bool {
        for &index in order {
            if js::len(&self.history[index].text) <= TEXT_HEAD + TEXT_TAIL + 40 {
                continue;
            }
            self.shrink(index, |entry| entry.text = abridge(&entry.text));
            if self.fits() {
                return true;
            }
        }
        false
    }

    fn collapse_messages(&mut self, order: &[usize]) -> bool {
        for &index in order {
            let entry = &self.history[index];
            if self.pinned(entry) || entry.text.is_empty() {
                continue;
            }
            let original = js::len(&self.messages[entry.i].text);
            self.shrink(index, |entry| {
                entry.text = format!("[… {original} chars omitted …]");
            });
            if self.fits() {
                return true;
            }
        }
        false
    }

    fn compact_calls(&mut self, order: &[usize]) -> Result<bool, JevError> {
        let by_message = calls_by_message(self.calls);
        for &index in order {
            let entry = &self.history[index];
            let Some(own) = by_message.get(&entry.i).filter(|_| !self.pinned(entry)) else {
                continue;
            };
            let lines = own
                .iter()
                .map(|call| compact_call(call))
                .collect::<Result<Vec<_>, _>>()?;
            self.shrink(index, |entry| {
                entry.tool_calls = Some(HistoryCalls::Lines(lines));
            });
            if self.fits() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Tira as mensagens antigas sem call até caber; devolve se coube.
    fn leave_out(&mut self, order: &[usize]) -> bool {
        let mut left = vec![false; self.history.len()];
        let mut fitted = false;
        for &index in order {
            let entry = &self.history[index];
            if self.pinned(entry) || entry.tool_calls.is_some() {
                continue;
            }
            left[index] = true;
            self.tokens -= self.per_entry[index];
            if self.fits() {
                fitted = true;
                break;
            }
        }
        let mut kept = left.iter().map(|out| !out);
        self.history.retain(|_| kept.next().unwrap_or(true));
        let mut kept = left.iter().map(|out| !out);
        self.per_entry.retain(|_| kept.next().unwrap_or(true));
        fitted
    }

    fn foldable(&self, entry: &HistoryEntry) -> bool {
        !self.pinned(entry)
            && entry.text.is_empty()
            && matches!(&entry.tool_calls, Some(HistoryCalls::Lines(lines)) if !lines.is_empty())
    }

    /// Junta as sequências de mensagens antigas só com calls numa entrada cada.
    fn merge_call_runs(&mut self) {
        let mut merged: Vec<HistoryEntry> = Vec::new();
        for entry in std::mem::take(&mut self.history) {
            let joins = merged.last().is_some_and(|previous| {
                previous.role == entry.role && self.foldable(previous) && self.foldable(&entry)
            });
            if joins
                && let Some(HistoryCalls::Lines(more)) = &entry.tool_calls
                && let Some(HistoryEntry {
                    tool_calls: Some(HistoryCalls::Lines(into)),
                    ..
                }) = merged.last_mut()
            {
                into.extend(more.iter().cloned());
                continue;
            }
            merged.push(entry);
        }
        self.history = merged;
        self.recount();
    }

    fn done(self, stage: StateStage) -> FittedState {
        FittedState {
            state: state_of(self.goal, self.history),
            tokens: self.tokens,
            stage,
        }
    }
}

fn state_of(goal: String, history: Vec<HistoryEntry>) -> CompactionState {
    CompactionState {
        context: STATE_CONTEXT.to_owned(),
        goal,
        history,
    }
}

/// Monta o estado com a conversa inteira e o encolhe até caber em `max_state_tokens`.
///
/// Os estágios, cada um só se o anterior não bastou: trunca as entradas das tools, abrevia os
/// textos longos dos mais antigos para os fixos, troca as mensagens antigas por uma nota, reduz
/// as calls antigas a uma linha, tira as mensagens antigas sem call e junta as sequências de
/// calls antigas. Falha quando nem isso basta.
pub fn fit_state(
    messages: &[Message],
    calls: &[ToolCall],
    options: &ResolvedOptions,
) -> Result<FittedState, JevError> {
    let mut fitter = Fitter::new(messages, calls, options);
    for (input_chars, stage) in INPUT_STAGES {
        fitter.rebuild(input_chars);
        if fitter.fits() {
            return Ok(fitter.done(stage));
        }
    }
    let order = fitter.order();
    if fitter.abridge_texts(&order) {
        return Ok(fitter.done(StateStage::TextsAbridged));
    }
    if fitter.collapse_messages(&order) {
        return Ok(fitter.done(StateStage::MessagesCollapsed));
    }
    if fitter.compact_calls(&order)? {
        return Ok(fitter.done(StateStage::CallsCompacted));
    }
    if fitter.leave_out(&order) {
        return Ok(fitter.done(StateStage::MessagesLeftOut));
    }
    fitter.merge_call_runs();
    if fitter.fits() {
        return Ok(fitter.done(StateStage::CallsMerged));
    }
    Err(JevError::StateTooLarge {
        tokens: fitter.tokens,
        limit: options.max_state_tokens,
    })
}

#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
