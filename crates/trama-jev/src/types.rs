//! Os tipos da lib: o transcript que entra, as calls pareadas, o estado que o Jev lê, as decisões
//! e o resultado. Os nomes dos campos em JSON são os da lib, que seguem o `SessionMessage` do
//! Claude Code.

use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};

/// Quem escreveu a mensagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

/// Um bloco `tool_use` de uma mensagem do assistente. `text` e `is_error` repetem o resultado
/// quando o transcript o guarda junto da call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUse {
    pub tool_use_id: String,
    pub tool: String,
    pub input: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(rename = "isError", default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

/// Um bloco `tool_result` de uma mensagem do usuário.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool_use_id: String,
    pub text: String,
    #[serde(rename = "isError", default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

/// Uma mensagem do transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub text: String,
    #[serde(rename = "toolUses")]
    pub tool_uses: Vec<ToolUse>,
    #[serde(
        rename = "toolResults",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub tool_results: Option<Vec<ToolResult>>,
}

impl Message {
    pub(crate) fn results(&self) -> &[ToolResult] {
        self.tool_results.as_deref().unwrap_or_default()
    }
}

/// Uma tool call pareada com o seu resultado pelo `tool_use_id`.
///
/// Os índices e o tamanho são `number` na lib e chegam assim às funções que recebem calls
/// prontas; [`collect_tool_calls`](crate::collect_tool_calls) só produz inteiros.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    /// O id curto do estado e das perguntas: `t1`, `t2`, …
    pub id: String,
    #[serde(rename = "tool_use_id")]
    pub tool_use_id: String,
    pub tool: String,
    pub input: Value,
    /// O índice da mensagem com o `tool_use`.
    pub call_index: f64,
    /// O índice da mensagem com o `tool_result`.
    pub result_index: f64,
    /// O tamanho do resultado em unidades UTF-16.
    pub result_chars: f64,
    pub is_error: bool,
    /// Na primeira mensagem ou entre as mais novas preservadas: nunca vai ao Jev.
    pub pinned: bool,
}

/// O que o Jev respondeu sobre uma call.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallAnswer {
    /// A probabilidade de a call ainda importar.
    pub keep_call: f64,
    /// A probabilidade de o resultado inteiro ainda precisar ficar literal.
    pub keep_result: f64,
}

/// O que acontece com uma call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallAction {
    Keep,
    DropResult,
    DropCall,
}

/// Por que a call teve essa ação.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionReason {
    Pinned,
    Kept,
    ResultDropped,
    CallDropped,
}

/// A decisão sobre uma call.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallDecision {
    pub id: String,
    pub tool: String,
    pub keep_call: f64,
    pub keep_result: f64,
    pub action: CallAction,
    pub reason: DecisionReason,
}

/// Uma call no estado: a entrada serializada e uma nota no lugar do resultado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryToolCall {
    pub id: String,
    pub tool: String,
    pub input: String,
    pub result: String,
}

/// As calls de uma entrada do estado: estruturadas, ou uma linha por call quando o estado
/// precisa encolher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryCalls {
    Calls(Vec<HistoryToolCall>),
    Lines(Vec<String>),
}

/// Uma mensagem no estado, com o índice dela no transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub i: usize,
    pub role: Role,
    pub text: String,
    pub tool_calls: Option<HistoryCalls>,
}

/// O estado mandado em cada request ao Jev: o histórico inteiro, sem os resultados.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionState {
    pub context: String,
    pub goal: String,
    pub history: Vec<HistoryEntry>,
}

/// O estágio de encolhimento de que o estado precisou para caber.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum StateStage {
    #[serde(rename = "full")]
    Full,
    #[serde(rename = "inputs<=200")]
    Inputs200,
    #[serde(rename = "inputs<=60")]
    Inputs60,
    #[serde(rename = "texts abridged")]
    TextsAbridged,
    #[serde(rename = "old messages collapsed")]
    MessagesCollapsed,
    #[serde(rename = "old calls compacted")]
    CallsCompacted,
    #[serde(rename = "old messages left out")]
    MessagesLeftOut,
    #[serde(rename = "old calls merged")]
    CallsMerged,
}

impl StateStage {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Inputs200 => "inputs<=200",
            Self::Inputs60 => "inputs<=60",
            Self::TextsAbridged => "texts abridged",
            Self::MessagesCollapsed => "old messages collapsed",
            Self::CallsCompacted => "old calls compacted",
            Self::MessagesLeftOut => "old messages left out",
            Self::CallsMerged => "old calls merged",
        }
    }
}

/// O estado já ajustado ao limite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FittedState {
    pub state: CompactionState,
    /// O tamanho estimado em tokens.
    pub tokens: usize,
    pub stage: StateStage,
}

/// As opções da compactação, todas opcionais; o que falta (ou não é finito) fica no padrão da
/// lib.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompactOptions {
    /// A tarefa em andamento; sem ela, os três últimos prompts.
    pub goal: Option<String>,
    /// A probabilidade mínima para uma call ou um resultado ficar. Padrão 0,5.
    pub keep_threshold: Option<f64>,
    /// As mensagens mais novas que nunca mudam (a primeira também fica). Padrão 6.
    pub preserve_recent_messages: Option<f64>,
    /// O teto estimado de tokens do estado. Padrão 25 000.
    pub max_state_tokens: Option<f64>,
    /// O teto estimado de tokens do estado mais um lote de perguntas. Padrão 30 000.
    pub max_request_tokens: Option<f64>,
    /// Os caracteres que um resultado truncado guarda. Padrão 300.
    pub truncate_head_chars: Option<f64>,
}

/// As opções com os padrões aplicados.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedOptions {
    pub goal: String,
    pub keep_threshold: f64,
    pub preserve_recent_messages: f64,
    pub max_state_tokens: f64,
    pub max_request_tokens: f64,
    pub truncate_head_chars: f64,
}

/// As estatísticas de uma compactação.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactStats {
    pub messages_before: usize,
    pub messages_after: usize,
    pub chars_before: usize,
    pub chars_after: usize,
    pub calls: usize,
    pub kept: usize,
    pub results_dropped: usize,
    pub calls_dropped: usize,
    pub pinned: usize,
    pub state_tokens: usize,
    /// O estágio de que o estado precisou; nenhum quando não houve request.
    #[serde(serialize_with = "stage_or_empty")]
    pub state_stage: Option<StateStage>,
    pub requests: usize,
    pub ms: u64,
}

#[allow(
    clippy::ref_option,
    clippy::trivially_copy_pass_by_ref,
    reason = "O `serialize_with` do serde recebe o campo por referência."
)]
fn stage_or_empty<S: Serializer>(
    stage: &Option<StateStage>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(stage.map_or("", StateStage::as_str))
}

/// O transcript compactado, as decisões por call e as estatísticas.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompactResult {
    /// As mensagens que ficam; as que nenhuma decisão tocou saem como entraram.
    pub messages: Vec<Message>,
    pub decisions: Vec<CallDecision>,
    pub stats: CompactStats,
}

impl CompactResult {
    /// A fração dos caracteres que a compactação tirou; 0 num transcript vazio.
    pub fn reduction_ratio(&self) -> f64 {
        crate::reduction_ratio(
            crate::js::num(self.stats.chars_before),
            crate::js::num(self.stats.chars_after),
        )
    }
}

/// Uma pergunta ao Jev. A lib só faz perguntas `noul`: a probabilidade de a afirmação valer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JevQuestion {
    Noul { instructions: String },
}

/// As perguntas de um request, pelo nome, na ordem em que vão.
pub type JevQuestions = indexmap::IndexMap<String, JevQuestion>;

/// A resposta do Jev: o objeto inteiro, com `answers` garantido como objeto ou lista.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct JevResponse(Map<String, Value>);

static NO_ANSWERS: Value = Value::Null;

impl JevResponse {
    /// Uma resposta só com estas respostas.
    pub fn from_answers(answers: Map<String, Value>) -> Self {
        let mut body = Map::new();
        body.insert("answers".to_owned(), Value::Object(answers));
        Self(body)
    }

    pub(crate) const fn from_body(body: Map<String, Value>) -> Self {
        Self(body)
    }

    /// O campo `answers`.
    pub fn answers(&self) -> &Value {
        self.0.get("answers").unwrap_or(&NO_ANSWERS)
    }

    /// O objeto inteiro, com `model` e `usage` quando o Jev os manda.
    pub const fn as_map(&self) -> &Map<String, Value> {
        &self.0
    }
}

impl From<&HistoryToolCall> for Value {
    fn from(call: &HistoryToolCall) -> Self {
        let mut map = Map::new();
        map.insert("id".to_owned(), Self::from(call.id.as_str()));
        map.insert("tool".to_owned(), Self::from(call.tool.as_str()));
        map.insert("input".to_owned(), Self::from(call.input.as_str()));
        map.insert("result".to_owned(), Self::from(call.result.as_str()));
        Self::Object(map)
    }
}

impl From<&HistoryEntry> for Value {
    fn from(entry: &HistoryEntry) -> Self {
        let mut map = Map::new();
        map.insert("i".to_owned(), Self::from(entry.i));
        map.insert("role".to_owned(), Self::from(entry.role.as_str()));
        map.insert("text".to_owned(), Self::from(entry.text.as_str()));
        match &entry.tool_calls {
            Some(HistoryCalls::Calls(calls)) => {
                map.insert(
                    "tool_calls".to_owned(),
                    calls.iter().map(Self::from).collect(),
                );
            }
            Some(HistoryCalls::Lines(lines)) => {
                map.insert(
                    "tool_calls".to_owned(),
                    lines.iter().map(String::as_str).collect(),
                );
            }
            None => {}
        }
        Self::Object(map)
    }
}

impl From<&CompactionState> for Value {
    fn from(state: &CompactionState) -> Self {
        let mut map = Map::new();
        map.insert("context".to_owned(), Self::from(state.context.as_str()));
        map.insert("goal".to_owned(), Self::from(state.goal.as_str()));
        map.insert(
            "history".to_owned(),
            state.history.iter().map(Self::from).collect(),
        );
        Self::Object(map)
    }
}

impl From<&JevQuestion> for Value {
    fn from(question: &JevQuestion) -> Self {
        let JevQuestion::Noul { instructions } = question;
        let mut map = Map::new();
        map.insert("type".to_owned(), Self::from("noul"));
        map.insert("instructions".to_owned(), Self::from(instructions.as_str()));
        Self::Object(map)
    }
}

/// As perguntas como o objeto JSON do request.
pub fn questions_value(questions: &JevQuestions) -> Value {
    Value::Object(
        questions
            .iter()
            .map(|(name, question)| (name.clone(), Value::from(question)))
            .collect(),
    )
}
