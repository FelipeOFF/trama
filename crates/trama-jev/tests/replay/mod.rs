//! A ponte entre os casos que o rust-anything gravou da lib TypeScript e o porte: lê cada
//! argumento como o JS o leria, chama a função do crate e devolve o resultado no formato da
//! gravação, com os marcadores do rust-anything (`{"$num": "NaN"}`, `{"$undefined": true}`,
//! `{"$utf16": [...]}`).
//!
//! O mesmo arquivo entra, por `#[path]`, nos crates de ponte do rust-anything, para o `diff` e o
//! `gate` conferirem o porte pelo Node. O Jev e os transportes daqui são falsos: nenhum request
//! sai do processo.

use std::sync::Mutex;

use serde_json::{Map, Value, json};
use trama_jev::{
    CallAnswer, CallDecision, CompactOptions, CompactResult, CompactionState, JevAsker, JevClient,
    JevClientOptions, JevError, JevQuestions, JevRequest, JevResponse, Message, RequestParams,
    ResolvedOptions, ToolCall, Transport, TransportResponse,
};

/// O resultado de um caso: o valor gravado em `ok`, ou a mensagem de um erro.
pub type Outcome = Result<Value, String>;

fn undefined() -> Value {
    json!({ "$undefined": true })
}

fn is_undefined(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.len() == 1 && o.get("$undefined") == Some(&Value::Bool(true)))
}

fn nullish(value: &Value) -> bool {
    value.is_null() || is_undefined(value)
}

fn arg(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or_else(undefined)
}

/// Um `number` do JS: número ou marcador.
fn number_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::Object(o) if o.len() == 1 => match o.get("$num")?.as_str()? {
            "NaN" => Some(f64::NAN),
            "Infinity" => Some(f64::INFINITY),
            "-Infinity" => Some(f64::NEG_INFINITY),
            "-0" => Some(-0.0),
            _ => None,
        },
        _ => None,
    }
}

/// O `ToNumber` que as contas e comparações do JS aplicam a um valor.
fn to_number(value: &Value) -> f64 {
    if let Some(n) = number_value(value) {
        return n;
    }
    match value {
        Value::Null => 0.0,
        Value::Bool(flag) => f64::from(u8::from(*flag)),
        Value::String(text) => string_to_number(text),
        _ => f64::NAN,
    }
}

fn string_to_number(text: &str) -> f64 {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
    match text {
        "" => 0.0,
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ if text
            .chars()
            .all(|c| c.is_ascii_digit() || "+-.eE".contains(c)) =>
        {
            text.parse().unwrap_or(f64::NAN)
        }
        _ => f64::NAN,
    }
}

/// Um número escrito como a gravação escreve: `NaN` e os infinitos viram marcador.
fn number_out(n: f64) -> Value {
    if n.is_nan() {
        json!({ "$num": "NaN" })
    } else if n.is_infinite() {
        json!({ "$num": if n > 0.0 { "Infinity" } else { "-Infinity" } })
    } else {
        json!(n)
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::String(text) => !text.is_empty(),
        Value::Number(_) => number_value(value).is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::Object(_) if number_value(value).is_some() => {
            number_value(value).is_some_and(|n| n != 0.0 && !n.is_nan())
        }
        _ => !is_undefined(value),
    }
}

/// O `String(value)` do JS para os valores que a gravação gera.
fn to_js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Array(_) => String::new(),
        _ if is_undefined(value) => "undefined".to_owned(),
        _ => match number_value(value) {
            Some(0.0) => "0".to_owned(),
            Some(n) => n.to_string(),
            None => "[object Object]".to_owned(),
        },
    }
}

/// A propriedade `key`, ou `None` quando falta ou é `undefined`. Ler de `null`/`undefined` falha,
/// como no JS; de outro primitivo, não há propriedade.
fn prop<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, String> {
    if nullish(value) {
        return Err(format!(
            "TypeError: Cannot read properties of null (reading '{key}')"
        ));
    }
    Ok(value
        .as_object()
        .and_then(|o| o.get(key))
        .filter(|v| !is_undefined(v)))
}

fn number_prop(value: &Value, key: &str) -> Result<f64, String> {
    Ok(prop(value, key)?.map_or(f64::NAN, to_number))
}

/// A propriedade como `typeof x === 'number'` a vê.
fn typed_number(value: &Value, key: &str) -> Result<Option<f64>, String> {
    Ok(prop(value, key)?.and_then(number_value))
}

fn string_prop(value: &Value, key: &str) -> Result<String, String> {
    Ok(prop(value, key)?.map_or_else(|| "undefined".to_owned(), to_js_string))
}

fn optional_string(value: &Value, key: &str) -> Result<Option<String>, String> {
    Ok(prop(value, key)?.filter(|v| !v.is_null()).map(to_js_string))
}

fn text_arg(value: &Value) -> Result<String, String> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "TypeError: not a string".to_owned())
}

fn decode<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|error| format!("TypeError: {error}"))
}

fn encode<T: serde::Serialize>(value: &T) -> Outcome {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

fn list(value: &Value) -> Result<&Vec<Value>, String> {
    value
        .as_array()
        .ok_or_else(|| "TypeError: not iterable".to_owned())
}

/// O que um `for … of` do JS percorre: os itens de uma lista ou os code points de uma string.
fn iterable(value: &Value) -> Result<Vec<Value>, String> {
    match value {
        Value::String(text) => Ok(text.chars().map(|c| Value::String(c.to_string())).collect()),
        _ => list(value).cloned(),
    }
}

/// As chaves que um `{ ...value }` do JS copia.
fn spread(value: &Value) -> Vec<(String, Value)> {
    match value {
        Value::Object(map) if !is_undefined(value) && number_value(value).is_none() => {
            map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        }
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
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
        _ => Vec::new(),
    }
}

/// Uma call como as funções da lib a leem: os campos que faltam ficam vazios.
fn tool_call(value: &Value) -> Result<ToolCall, String> {
    Ok(ToolCall {
        id: string_prop(value, "id")?,
        tool_use_id: string_prop(value, "tool_use_id")?,
        tool: string_prop(value, "tool")?,
        input: prop(value, "input")?.cloned().unwrap_or(Value::Null),
        call_index: number_prop(value, "callIndex")?,
        result_index: number_prop(value, "resultIndex")?,
        result_chars: number_prop(value, "resultChars")?,
        is_error: prop(value, "isError")?.is_some_and(truthy),
        pinned: prop(value, "pinned")?.is_some_and(truthy),
    })
}

fn tool_calls(value: &Value) -> Result<Vec<ToolCall>, String> {
    iterable(value)?.iter().map(tool_call).collect()
}

/// As opções já resolvidas que uma função da lib lê de um objeto parcial.
fn resolved(value: &Value) -> Result<ResolvedOptions, String> {
    Ok(ResolvedOptions {
        goal: prop(value, "goal")?
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        keep_threshold: number_prop(value, "keepThreshold")?,
        preserve_recent_messages: number_prop(value, "preserveRecentMessages")?,
        max_state_tokens: number_prop(value, "maxStateTokens")?,
        max_request_tokens: number_prop(value, "maxRequestTokens")?,
        truncate_head_chars: number_prop(value, "truncateHeadChars")?,
    })
}

fn compact_options(value: &Value) -> Result<CompactOptions, String> {
    if is_undefined(value) {
        return Ok(CompactOptions::default());
    }
    Ok(CompactOptions {
        goal: optional_string(value, "goal")?,
        keep_threshold: typed_number(value, "keepThreshold")?,
        preserve_recent_messages: typed_number(value, "preserveRecentMessages")?,
        max_state_tokens: typed_number(value, "maxStateTokens")?,
        max_request_tokens: typed_number(value, "maxRequestTokens")?,
        truncate_head_chars: typed_number(value, "truncateHeadChars")?,
    })
}

fn decision(value: &Value) -> Result<CallDecision, String> {
    let action = match prop(value, "action")?.and_then(Value::as_str) {
        Some("drop_result") => trama_jev::CallAction::DropResult,
        Some("drop_call") => trama_jev::CallAction::DropCall,
        _ => trama_jev::CallAction::Keep,
    };
    Ok(CallDecision {
        id: string_prop(value, "id")?,
        tool: String::new(),
        keep_call: 0.0,
        keep_result: 0.0,
        action,
        reason: trama_jev::DecisionReason::Kept,
    })
}

/// Uma string do JS: texto, ou o marcador quando há metade de par substituto.
fn units_out(units: &[u16]) -> Value {
    String::from_utf16(units).map_or_else(|_| json!({ "$utf16": units }), Value::String)
}

fn fitted(messages: &Value, calls: &Value, options: &Value) -> Outcome {
    let messages: Vec<Message> = decode(messages)?;
    let calls = tool_calls(calls)?;
    let options = resolved(options)?;
    let fitted =
        trama_jev::fit_state(&messages, &calls, &options).map_err(|error| error.to_string())?;
    Ok(json!({
        "state": Value::from(&fitted.state),
        "tokens": fitted.tokens,
        "stage": fitted.stage.as_str(),
    }))
}

/// `batchCalls` devolve as mesmas calls que recebeu, em lotes seguidos.
fn batched(calls: &Value, state_tokens: &Value, options: &Value) -> Outcome {
    let options = resolved(options)?;
    let raw = iterable(calls)?;
    let parsed = tool_calls(calls)?;
    let batches = trama_jev::batch_calls(&parsed, to_number(state_tokens), &options)
        .map_err(|error| error.to_string())?;
    let mut start = 0;
    let mut out = Vec::new();
    for batch in batches {
        out.push(Value::Array(raw[start..start + batch.len()].to_vec()));
        start += batch.len();
    }
    Ok(Value::Array(out))
}

/// `decideCall` espalha a resposta inteira na decisão (`{ id, tool, ...answer }`); a ação e o
/// motivo vêm do porte.
fn decided(call: &Value, answer: &Value, options: &Value) -> Outcome {
    let (id, tool) = (prop(call, "id")?.cloned(), prop(call, "tool")?.cloned());
    let parsed = tool_call(call)?;
    let (answer_value, options) = if parsed.pinned {
        (
            CallAnswer {
                keep_call: 0.0,
                keep_result: 0.0,
            },
            trama_jev::DEFAULT_OPTIONS,
        )
    } else {
        let keep_result = number_prop(answer, "keepResult")?;
        let keep_call = number_prop(answer, "keepCall")?;
        let threshold = number_prop(options, "keepThreshold")?;
        let options = ResolvedOptions {
            keep_threshold: threshold,
            ..trama_jev::DEFAULT_OPTIONS
        };
        (
            CallAnswer {
                keep_call,
                keep_result,
            },
            options,
        )
    };
    let decision = trama_jev::decide_call(&parsed, answer_value, &options);
    let mut out = Map::new();
    out.insert("id".to_owned(), id.unwrap_or_else(undefined));
    out.insert("tool".to_owned(), tool.unwrap_or_else(undefined));
    out.extend(spread(answer));
    let shape = encode(&decision)?;
    out.insert("action".to_owned(), shape["action"].clone());
    out.insert("reason".to_owned(), shape["reason"].clone());
    Ok(Value::Object(out))
}

/// `applyDecisions` mapeia as calls (`calls.map`, só lista) e percorre as decisões e as
/// mensagens com `for … of`.
fn applied(messages: &Value, decisions: &Value, calls: &Value, head: &Value) -> Outcome {
    let calls = list(calls)?
        .iter()
        .map(tool_call)
        .collect::<Result<Vec<_>, _>>()?;
    let decisions = iterable(decisions)?
        .iter()
        .map(decision)
        .collect::<Result<Vec<_>, _>>()?;
    let messages: Vec<Message> = decode(messages)?;
    let kept = trama_jev::apply_decisions(&messages, &decisions, &calls, to_number(head));
    messages_out(&messages, &kept)
}

/// As mensagens que saem, no formato do JS: o resultado truncado é um objeto novo,
/// `{ tool_use_id, text, isError: result.isError }`, que guarda a chave `isError` mesmo quando
/// ela é `undefined`. Um resultado sem `isError` cujo texto não veio da entrada é essa cópia.
fn messages_out(input: &[Message], kept: &[Message]) -> Outcome {
    let originals: Vec<(&str, &str)> = input
        .iter()
        .flat_map(|message| message.tool_results.iter().flatten())
        .map(|result| (result.tool_use_id.as_str(), result.text.as_str()))
        .collect();
    let mut out = encode(&kept)?;
    for result in out
        .as_array_mut()
        .into_iter()
        .flatten()
        .filter_map(|message| message.get_mut("toolResults")?.as_array_mut())
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        let id = result
            .get("tool_use_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let text = result
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !result.contains_key("isError") && !originals.contains(&(id, text)) {
            result.insert("isError".to_owned(), undefined());
        }
    }
    Ok(out)
}

fn ratio(result: &Value) -> Outcome {
    let stats = prop(result, "stats")?.cloned().unwrap_or_else(undefined);
    let before = number_prop(&stats, "charsBefore")?;
    let after = number_prop(&stats, "charsAfter")?;
    Ok(number_out(trama_jev::reduction_ratio(before, after)))
}

fn request(params: &Value, state: &Value, questions: &Value) -> Outcome {
    let api_key = string_prop(params, "apiKey")?;
    let model = optional_string(params, "model")?;
    let base_url = optional_string(params, "baseUrl")?;
    let params = RequestParams {
        api_key: &api_key,
        model: model.as_deref(),
        base_url: base_url.as_deref(),
    };
    encode(&trama_jev::build_request(&params, state, questions))
}

fn parsed(status: &Value, ok: &Value, text: &Value) -> Outcome {
    let status = to_uint16(to_number(status));
    let response = trama_jev::parse_response(status, truthy(ok), &to_js_string(text))
        .map_err(|error| error.to_string())?;
    Ok(Value::Object(response.as_map().clone()))
}

fn noul(answers: &Value, name: &Value) -> Outcome {
    if nullish(answers) {
        return Err("TypeError: Cannot read properties of null".to_owned());
    }
    trama_jev::noul_answer(answers, &to_js_string(name))
        .map(Value::from)
        .map_err(|error| error.to_string())
}

/// As mensagens que o filtro de `goalFromMessages` lê: ele só olha o resto de uma mensagem do
/// usuário, então os outros valores (que não têm `role`) não precisam ser mensagens.
fn prompts(messages: &Value) -> Result<Vec<Message>, String> {
    let mut read = Vec::new();
    for message in list(messages)? {
        if prop(message, "role")?.and_then(Value::as_str) == Some("user") {
            read.push(decode(message)?);
        }
    }
    Ok(read)
}

/// `questionsFor`. Num template do JS, o tamanho que falta escreve `undefined`, que um `f64` não
/// representa: o porte escreve `NaN` e a troca volta ao texto do JS.
fn questions(call: &Value) -> Outcome {
    let parsed = tool_call(call)?;
    let mut out = trama_jev::questions_value(&trama_jev::questions_for(&parsed));
    if prop(call, "resultChars")?.is_none()
        && let Some(Value::String(text)) =
            out.pointer_mut(&format!("/result_{}/instructions", parsed.id))
    {
        *text = text.replace(", NaN chars)", ", undefined chars)");
    }
    Ok(out)
}

/// Chama a função síncrona `name` da lib com os argumentos gravados; `None` para as outras.
pub fn call(name: &str, args: &[Value]) -> Option<Outcome> {
    let a = |index| arg(args, index);
    Some(match name {
        "estimateTokens" => text_arg(&a(0)).map(|text| json!(trama_jev::estimate_tokens(&text))),
        "truncate" => text_arg(&a(0)).map(|text| {
            let units: Vec<u16> = text.encode_utf16().collect();
            units_out(&trama_jev::truncate_units(&units, to_number(&a(1))))
        }),
        "isPinned" => Ok(json!(trama_jev::is_pinned(
            to_number(&a(0)),
            to_number(&a(1)),
            to_number(&a(2))
        ))),
        "collectToolCalls" => decode::<Vec<Message>>(&a(0)).and_then(|messages| {
            encode(&trama_jev::collect_tool_calls(&messages, to_number(&a(1))))
        }),
        "goalFromMessages" => {
            prompts(&a(0)).map(|messages| json!(trama_jev::goal_from_messages(&messages)))
        }
        "fitState" => fitted(&a(0), &a(1), &a(2)),
        "resolveOptions" => {
            compact_options(&a(0)).and_then(|options| encode(&trama_jev::resolve_options(&options)))
        }
        "questionsFor" => questions(&a(0)),
        "batchCalls" => batched(&a(0), &a(1), &a(2)),
        "decideCall" => decided(&a(0), &a(1), &a(2)),
        "applyDecisions" => applied(&a(0), &a(1), &a(2), &a(3)),
        "messageChars" => {
            decode::<Message>(&a(0)).map(|message| json!(trama_jev::message_chars(&message)))
        }
        "reductionRatio" => ratio(&a(0)),
        "buildJevRequest" => request(&a(0), &a(1), &a(2)),
        "parseJevResponse" => parsed(&a(0), &a(1), &a(2)),
        "noulAnswer" => noul(&a(0), &a(1)),
        _ => return None,
    })
}

// ---- o Jev e o transporte falsos do harness ------------------------------------------------

/// O Jev roteirizado (`FakeJev` do harness), lido só quando um request acontece, como no JS.
struct Script(Value);

impl Script {
    /// As respostas de um request às perguntas `names`.
    fn answers(&self, names: &[String], request: usize) -> Result<Map<String, Value>, String> {
        let jev = &self.0;
        let mut answers = Map::new();
        if prop(jev, "dropAnswersOf")?.and_then(number_value) == Some(count(request)) {
            return Ok(answers);
        }
        let explicit = prop(jev, "answers")?.filter(|v| truthy(v));
        if explicit.is_some_and(|v| !v.is_object() && !v.is_array()) {
            return Err("TypeError: Cannot use 'in' operator".to_owned());
        }
        for name in names {
            let kind = if name.starts_with("call_") {
                "call"
            } else {
                "result"
            };
            let scripted = prop(jev, kind)?
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!(1));
            let answer = explicit
                .and_then(|map| map.as_object()?.get(name))
                .cloned()
                .unwrap_or_else(|| json!({ "type": "noul", "noul": scripted }));
            answers.insert(name.clone(), plain(answer));
        }
        Ok(answers)
    }

    fn fails(&self, request: usize) -> Result<Option<String>, String> {
        let Some(fail) = prop(&self.0, "fail")? else {
            return Ok(None);
        };
        let only = prop(&self.0, "failRequest")?;
        let hit = only.is_none_or(|n| !truthy(n) || number_value(n) == Some(count(request)));
        Ok(hit.then(|| to_js_string(fail)))
    }
}

/// O número de um request, como o contador do harness.
fn count(request: usize) -> f64 {
    f64::from(u32::try_from(request).unwrap_or(u32::MAX))
}

/// Um valor sem os marcadores de número: `NaN` e infinitos viram `null`, como no
/// `JSON.stringify`, e `-0` vira `0`.
fn plain(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(plain).collect()),
        Value::Object(map) if number_value(&Value::Object(map.clone())).is_some() => {
            let n = number_value(&Value::Object(map)).unwrap_or(f64::NAN);
            if n.is_finite() {
                json!(n + 0.0)
            } else {
                Value::Null
            }
        }
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, plain(v))).collect()),
        other => other,
    }
}

fn names(questions: &Value) -> Vec<String> {
    match questions {
        Value::Object(map) if !is_undefined(questions) => map.keys().cloned().collect(),
        Value::Array(items) => (0..items.len()).map(|i| i.to_string()).collect(),
        Value::String(text) => (0..text.encode_utf16().count())
            .map(|i| i.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

#[derive(Default)]
struct Requests {
    seen: Vec<Value>,
    first: Option<String>,
}

/// O `JevAsker` do `compactScripted`.
struct ScriptedAsker {
    script: Script,
    requests: Mutex<Requests>,
}

impl JevAsker for ScriptedAsker {
    fn ask(
        &self,
        state: &CompactionState,
        questions: &JevQuestions,
    ) -> impl Future<Output = Result<JevResponse, JevError>> + Send {
        std::future::ready(self.answer(state, questions))
    }
}

impl ScriptedAsker {
    /// Records the request and answers it from the script, without waiting on anything.
    fn answer(
        &self,
        state: &CompactionState,
        questions: &JevQuestions,
    ) -> Result<JevResponse, JevError> {
        let state = Value::from(state);
        let text = serde_json::to_string(&state).unwrap_or_default();
        let request = {
            let mut requests = self
                .requests
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let questions = trama_jev::questions_value(questions);
            let entry = match &requests.first {
                None => json!({ "questions": questions, "state": state }),
                Some(first) => json!({ "questions": questions, "sameState": *first == text }),
            };
            requests.first.get_or_insert(text);
            requests.seen.push(entry);
            requests.seen.len()
        };
        let fail = self.script.fails(request).map_err(JevError::Transport)?;
        if let Some(message) = fail {
            return Err(JevError::Transport(message));
        }
        let names: Vec<String> = questions.keys().cloned().collect();
        let answers = self
            .script
            .answers(&names, request)
            .map_err(JevError::Transport)?;
        Ok(JevResponse::from_answers(answers))
    }
}

/// O `fetch` falso do harness: grava o request e responde pelo roteiro.
struct FakeFetch {
    reply: Value,
    script: Script,
    seen: Mutex<Vec<Value>>,
}

/// O `unsigned short` do `WebIDL`: o número truncado, módulo 2^16.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "O resto euclidiano fica em [0, 65536)."
)]
fn to_uint16(n: f64) -> u16 {
    if n.is_finite() {
        (n.trunc().rem_euclid(65_536.0)) as u16
    } else {
        0
    }
}

impl FakeFetch {
    fn respond(&self, request: &JevRequest, count: usize) -> Result<TransportResponse, String> {
        if let Some(throws) = prop(&self.reply, "throws")? {
            return Err(to_js_string(throws));
        }
        let body = if let Some(body) = prop(&self.reply, "body")?.filter(|v| !v.is_null()) {
            to_js_string(body)
        } else {
            let sent: Value = serde_json::from_str(&request.body).map_err(|e| e.to_string())?;
            let questions = sent.get("questions").cloned().unwrap_or(Value::Null);
            let answers = self.script.answers(&names(&questions), count)?;
            serde_json::to_string(&json!({ "answers": answers })).map_err(|e| e.to_string())?
        };
        let status = prop(&self.reply, "status")?
            .filter(|v| !v.is_null())
            .map_or(200, |v| to_uint16(to_number(v)));
        if !(200..=599).contains(&status) {
            return Err(
                "RangeError: init[\"status\"] must be in the range of 200 to 599".to_owned(),
            );
        }
        if matches!(status, 204 | 205 | 304) {
            return Err("TypeError: Response with null body status cannot have body".to_owned());
        }
        Ok(TransportResponse { status, body })
    }
}

impl Transport for &FakeFetch {
    fn send(
        &self,
        request: &JevRequest,
    ) -> impl Future<Output = Result<TransportResponse, JevError>> + Send {
        std::future::ready(self.record(request))
    }
}

impl FakeFetch {
    /// Records the request and answers it from the script, without waiting on anything.
    fn record(&self, request: &JevRequest) -> Result<TransportResponse, JevError> {
        let count = {
            let mut seen = self
                .seen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            seen.push(json!({
                "url": request.url,
                "method": request.method,
                "headers": request.headers,
                "body": request.body,
            }));
            seen.len()
        };
        self.respond(request, count).map_err(JevError::Transport)
    }
}

fn result_out(input: &[Message], result: &CompactResult, requests: Vec<Value>) -> Outcome {
    let mut stats = encode(&result.stats)?;
    if let Some(map) = stats.as_object_mut() {
        map.shift_remove("ms");
    }
    Ok(json!({
        "messages": messages_out(input, &result.messages)?,
        "decisions": encode(&result.decisions)?,
        "stats": stats,
        "requests": requests,
    }))
}

/// O `{ ...options, apiKey: options.apiKey ?? '' }` do harness.
fn client_options(options: &Value) -> Result<JevClientOptions, String> {
    let api_key = prop(options, "apiKey")?
        .filter(|v| truthy(v))
        .map(to_js_string);
    Ok(JevClientOptions {
        api_key,
        model: optional_string(options, "model")?,
        base_url: optional_string(options, "baseUrl")?,
    })
}

async fn compact_scripted(messages: &Value, options: &Value, jev: &Value) -> Outcome {
    let messages: Vec<Message> = decode(messages)?;
    let options = compact_options(options)?;
    let asker = ScriptedAsker {
        script: Script(jev.clone()),
        requests: Mutex::default(),
    };
    let result = trama_jev::compact(&messages, &asker, &options)
        .await
        .map_err(|error| error.to_string())?;
    let requests = asker
        .requests
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    result_out(&messages, &result, requests.seen)
}

async fn client_ask(options: &Value, state: &Value, questions: &Value, reply: &Value) -> Outcome {
    let client_options = client_options(options)?;
    let fetch = FakeFetch {
        reply: reply.clone(),
        script: Script(json!({})),
        seen: Mutex::default(),
    };
    let response = JevClient::new(client_options, &fetch)
        .ask_json(state, questions)
        .await
        .map_err(|error| error.to_string())?;
    let seen = fetch
        .seen
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(json!({ "requests": seen, "response": response.as_map() }))
}

async fn compact_messages_scripted(
    messages: &Value,
    options: &Value,
    reply: &Value,
    jev: &Value,
) -> Outcome {
    let messages: Vec<Message> = decode(messages)?;
    let client_options = client_options(options)?;
    let options = compact_options(options)?;
    let fetch = FakeFetch {
        reply: reply.clone(),
        script: Script(jev.clone()),
        seen: Mutex::default(),
    };
    let result = trama_jev::compact_messages(&messages, client_options, &options, &fetch)
        .await
        .map_err(|error| error.to_string())?;
    let seen = fetch
        .seen
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    result_out(&messages, &result, seen)
}

/// Chama a função assíncrona `name` do harness com os argumentos gravados; `None` para as
/// outras.
pub async fn call_async(name: &str, args: &[Value]) -> Option<Outcome> {
    let a = |index| arg(args, index);
    Some(match name {
        "compactScripted" => compact_scripted(&a(0), &a(1), &a(2)).await,
        "clientAsk" => client_ask(&a(0), &a(1), &a(2), &a(3)).await,
        "compactMessagesScripted" => compact_messages_scripted(&a(0), &a(1), &a(2), &a(3)).await,
        _ => return None,
    })
}
