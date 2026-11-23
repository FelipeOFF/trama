//! O fast-jev-compaction como método da compactação da thread (H25, H26): o Jev diz quais tool
//! calls antigas saem da thread e quais resultados ficam truncados, e o resto fica literal.
//!
//! A setting [`METHOD_SETTING`] escolhe o método: `reference`, o padrão, ou `jev`, que vale para
//! todos os providers no lugar da compactação nativa e do resumo. Os parâmetros do Jev ficam em
//! [`JEV_SETTING`], com os padrões da lib, e a chave vem de `TYPESAFE_API_KEY` ou da credencial
//! guardada da `TypeSafe`. Quando o Jev falha, a chave falta, o estado não cabe ou a redução fica
//! abaixo de 25%, a compactação segue pelo método da referência.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use trama_core::external;
use trama_core::{
    CompactionContent, CompactionMethod, ContentBlock, Message, Purpose, RemovedCall, Role,
    TokenUsage, TruncatedCall, Turn,
};
use trama_jev::{
    CallAction, CompactOptions, CompactResult, CompactionState, HttpTransport, JevAsker, JevClient,
    JevClientOptions, JevError, JevQuestions, JevResponse,
};
use trama_llm::credentials::{Credential, Credentials, ProviderId, Resolved};

use super::{Billed, Compacted, Job, Method, Pending};
use crate::{Settings, SettingsError};

/// A setting do método da compactação da thread: `reference`, o padrão, ou `jev`.
pub const METHOD_SETTING: &str = "compaction.method";

/// A seção das settings com os parâmetros do Jev (H26), lidas na instância e no workspace, com o
/// padrão da lib quando a chave falta (H44):
///
/// - `keep_threshold` (número, 0,5): o limiar `noul` a partir do qual a call fica na thread;
/// - `preserve_recent_messages` (número, 6): as mensagens mais novas ficam fixas, fora da decisão
///   do Jev;
/// - `max_state_tokens` (número, 25.000): o maior estado mandado ao System One;
/// - `max_request_tokens` (número, 30.000): o maior request ao System One;
/// - `truncate_head_chars` (número, 300): a cabeça que fica de um resultado truncado;
/// - `model` (texto, `jev-latest`): o modelo do System One;
/// - `url` (texto, o System One da `TypeSafe`): o endereço do System One;
/// - `timeout_secs` (número ≥ 0, 120): o maior tempo de espera da resposta do System One, em
///   segundos; vencido, a compactação cai para o método da referência. 0 desliga o limite.
pub const JEV_SETTING: &str = "compaction.jev";

/// A setting do prazo da resposta do System One, dentro de [`JEV_SETTING`].
const TIMEOUT_SETTING: &str = "compaction.jev.timeout_secs";

/// O provider de acesso e do modelo do Jev no registro de uso: o nome da `TypeSafe`.
fn typesafe() -> String {
    ProviderId::TypeSafe.name().into_owned()
}

/// A menor fração dos caracteres da thread que o Jev precisa tirar para a compactação dele valer.
const MIN_REDUCTION: f64 = 0.25;

/// O prazo padrão da chamada ao System One, em segundos: sem resposta nele, o turno não fica
/// preso e a compactação segue pelo método da referência.
const DEFAULT_TIMEOUT_SECS: f64 = 120.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum MethodName {
    #[default]
    Reference,
    Jev,
}

/// Os parâmetros do Jev nas settings; o que falta fica no padrão da lib (H26).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct JevSettings {
    keep_threshold: Option<f64>,
    preserve_recent_messages: Option<f64>,
    max_state_tokens: Option<f64>,
    max_request_tokens: Option<f64>,
    truncate_head_chars: Option<f64>,
    model: Option<String>,
    url: Option<String>,
    timeout_secs: Option<f64>,
}

/// A setting do pedido de resumo nos providers sem compactação nativa (J35): `conversation`, o
/// padrão, ou `transcript`.
pub const SUMMARY_REQUEST_SETTING: &str = "compaction.summary_request";

/// A setting que compacta a thread antes de um request passar do limiar de contexto longo do
/// preço do modelo (J42), desligada por padrão.
pub const AVOID_LONG_CONTEXT_SETTING: &str = "compaction.avoid_long_context";

/// Como o resumo pede ao modelo, nos providers sem compactação nativa (J35).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryRequest {
    /// Continua a conversa da rodada, com o mesmo prefixo e o marcador de cache, quando o cache
    /// está quente; senão, o transcript.
    #[default]
    Conversation,
    /// Sempre o transcript em texto numa mensagem só.
    Transcript,
}

/// O que as settings decidem da compactação da thread.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompactionSettings {
    /// Os parâmetros do Jev, quando ele é o método.
    jev: Option<Box<JevSettings>>,
    /// A [`SUMMARY_REQUEST_SETTING`].
    pub summary_request: SummaryRequest,
    /// A [`AVOID_LONG_CONTEXT_SETTING`].
    pub avoid_long_context: bool,
}

impl CompactionSettings {
    /// O método e os parâmetros do Jev; um valor que não serve é recusado com a chave dele. Um
    /// `timeout_secs` que não cabe numa [`Duration`] é recusado em vez de estourar na conversão.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        let method: MethodName = settings.get(METHOD_SETTING)?.unwrap_or_default();
        let jev: JevSettings = settings.get(JEV_SETTING)?.unwrap_or_default();
        if let Some(seconds) = jev.timeout_secs
            && Duration::try_from_secs_f64(seconds).is_err()
        {
            return Err(SettingsError::invalid(
                TIMEOUT_SETTING,
                settings.origin(&["compaction", "jev", "timeout_secs"]),
                format!("precisa ser um número de segundos de 0 a {}", u64::MAX),
            ));
        }
        Ok(Self {
            jev: (method == MethodName::Jev).then(|| Box::new(jev)),
            summary_request: settings.get(SUMMARY_REQUEST_SETTING)?.unwrap_or_default(),
            avoid_long_context: settings.get(AVOID_LONG_CONTEXT_SETTING)?.unwrap_or(false),
        })
    }

    /// O Jev, quando as settings o escolhem, com a chave das credenciais.
    pub fn jev(&self, credentials: Arc<Credentials>) -> Option<Jev> {
        self.jev.as_deref().map(|settings| Jev {
            settings: settings.clone(),
            credentials,
        })
    }
}

/// O fast-jev-compaction, falando com o System One da `TypeSafe`.
pub struct Jev {
    settings: JevSettings,
    credentials: Arc<Credentials>,
}

impl Method for Jev {
    fn method(&self) -> CompactionMethod {
        CompactionMethod::Jev
    }

    fn billed(&self, _turn: &Turn) -> Billed {
        Billed {
            purpose: Purpose::Jev,
            access_provider: typesafe(),
            model_provider: Some(typesafe()),
            model: self
                .settings
                .model
                .clone()
                .unwrap_or_else(|| trama_jev::DEFAULT_MODEL.to_owned()),
            in_turn: false,
        }
    }

    fn compact<'a>(&'a self, job: Job<'a>) -> Pending<'a> {
        Box::pin(self.run(job))
    }
}

impl Jev {
    const fn options(&self) -> CompactOptions {
        let settings = &self.settings;
        CompactOptions {
            goal: None,
            keep_threshold: settings.keep_threshold,
            preserve_recent_messages: settings.preserve_recent_messages,
            max_state_tokens: settings.max_state_tokens,
            max_request_tokens: settings.max_request_tokens,
            truncate_head_chars: settings.truncate_head_chars,
        }
    }

    /// O prazo da chamada ao System One, das settings ou o padrão; `None` com o limite desligado.
    fn timeout(&self) -> Option<Duration> {
        let seconds = self.settings.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
        (seconds > 0.0).then(|| Duration::from_secs_f64(seconds))
    }

    async fn run(&self, job: Job<'_>) -> Compacted {
        let api_key = match typesafe_key(Arc::clone(&self.credentials)).await {
            Ok(key) => key,
            Err(message) => return failed(message, Vec::new()),
        };
        let messages: Vec<trama_jev::Message> = job.messages.iter().map(to_jev).collect();
        let client = JevClientOptions {
            api_key,
            model: self.settings.model.clone(),
            base_url: self.settings.url.clone(),
        };
        let options = self.options();
        let metered = Metered::new(JevClient::new(client, HttpTransport::default()));
        let compacting = trama_jev::compact(&messages, &metered, &options);
        let result = tokio::select! {
            result = answered(self.timeout(), compacting) => result,
            () = job.cancel.cancelled() => {
                return Compacted::Cancelled { attempts: metered.spent().measured };
            }
        };
        let spent = metered.spent();
        let result = match result {
            Ok(result) => result,
            Err(seconds) => {
                return failed(
                    format!("o Jev não respondeu em {seconds} s (compaction.jev.timeout_secs)"),
                    spent.measured,
                );
            }
        };
        match result {
            Ok(result) if result.reduction_ratio() >= MIN_REDUCTION => Compacted::Done {
                content: marker(&messages, &result, &options),
                attempts: spent.measured,
                unmeasured: spent.unmeasured,
            },
            Ok(result) => failed(
                format!(
                    "o Jev tiraria {:.0}% da thread, menos que os 25% que valem a compactação",
                    result.reduction_ratio() * 100.0
                ),
                spent.measured,
            ),
            Err(error) => failed(error.to_string(), spent.measured),
        }
    }
}

/// O que o System One informou de uso nas respostas de uma compactação.
#[derive(Debug, Default)]
struct Spent {
    /// O uso de cada resposta que o trouxe, na ordem de chegada.
    measured: Vec<TokenUsage>,
    /// Se alguma resposta veio sem uso.
    unmeasured: bool,
}

/// O cliente do Jev que guarda o uso de cada resposta do System One (J24).
struct Metered {
    client: JevClient<HttpTransport>,
    spent: Mutex<Spent>,
}

impl Metered {
    fn new(client: JevClient<HttpTransport>) -> Self {
        Self {
            client,
            spent: Mutex::default(),
        }
    }

    /// O uso das respostas que chegaram até aqui.
    fn spent(&self) -> Spent {
        std::mem::take(&mut *self.spent.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl JevAsker for Metered {
    async fn ask(
        &self,
        state: &CompactionState,
        questions: &JevQuestions,
    ) -> Result<JevResponse, JevError> {
        let response = self.client.ask(state, questions).await?;
        let usage = reported(response.as_map().get("usage"));
        let mut spent = self.spent.lock().unwrap_or_else(PoisonError::into_inner);
        match usage {
            Some(usage) => spent.measured.push(usage),
            None => spent.unmeasured = true,
        }
        drop(spent);
        Ok(response)
    }
}

/// O uso que uma resposta do System One traz em `usage`, com `input_tokens` e `output_tokens`;
/// `None` sem um dos dois como número.
fn reported(usage: Option<&serde_json::Value>) -> Option<TokenUsage> {
    let usage = usage?;
    let tokens = |name: &str| usage.get(name).and_then(serde_json::Value::as_u64);
    Some(TokenUsage {
        input: tokens("input_tokens")?,
        output: tokens("output_tokens")?,
        ..TokenUsage::default()
    })
}

const fn failed(message: String, attempts: Vec<TokenUsage>) -> Compacted {
    Compacted::Failed { message, attempts }
}

/// O resultado da compactação, ou os segundos do prazo que venceu sem resposta do System One.
/// Sem prazo, espera a resposta pelo tempo que for.
async fn answered(
    limit: Option<Duration>,
    compacting: impl Future<Output = Result<CompactResult, JevError>>,
) -> Result<Result<CompactResult, JevError>, f64> {
    match limit {
        Some(limit) => tokio::time::timeout(limit, compacting)
            .await
            .map_err(|_| limit.as_secs_f64()),
        None => Ok(compacting.await),
    }
}

/// A chave da `TypeSafe`: a de `TYPESAFE_API_KEY` ou a guardada, lida fora do runtime, porque o
/// keychain pode esperar a pessoa.
async fn typesafe_key(credentials: Arc<Credentials>) -> Result<Option<String>, String> {
    let resolved = tokio::task::spawn_blocking(move || {
        credentials
            .resolve(&ProviderId::TypeSafe)
            .map_err(|error| error.to_string())
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()));
    match resolved {
        Ok(Some(Resolved {
            credential: Credential::ApiKey { key },
            ..
        })) => Ok(Some(key)),
        Ok(_) => Ok(None),
        Err(error) => Err(format!("não foi possível ler a chave da TypeSafe: {error}")),
    }
}

/// A mensagem como a lib a lê: o texto, as tool calls e os resultados. O raciocínio fica de fora,
/// e o conteúdo externo vira o texto que um provider leria.
fn to_jev(message: &Message) -> trama_jev::Message {
    let blocks = external::as_text(&message.content);
    let mut text = Vec::new();
    let mut tool_uses = Vec::new();
    let mut tool_results = Vec::new();
    for block in blocks.iter() {
        match block {
            ContentBlock::Text { text: said } => text.push(said.as_str()),
            ContentBlock::ToolUse { id, name, input } => tool_uses.push(trama_jev::ToolUse {
                tool_use_id: id.clone(),
                tool: name.clone(),
                input: input.clone(),
                text: None,
                is_error: None,
            }),
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => tool_results.push(trama_jev::ToolResult {
                tool_use_id: tool_use_id.clone(),
                text: content.clone(),
                is_error: is_error.then_some(true),
            }),
            ContentBlock::Thinking(_)
            | ContentBlock::External(_)
            | ContentBlock::Hook(_)
            | ContentBlock::Settings(_)
            | ContentBlock::Cache(_) => {}
        }
    }
    let role = if message.role == Role::Assistant {
        trama_jev::Role::Assistant
    } else {
        trama_jev::Role::User
    };
    trama_jev::Message {
        role,
        text: text.join("\n"),
        tool_uses,
        tool_results: (!tool_results.is_empty()).then_some(tool_results),
    }
}

/// O marcador da compactação: as calls que saíram e as que ficaram com o resultado truncado.
///
/// As decisões nomeiam a call pelo id curto da lib, que volta ao `tool_use_id` pelo mesmo
/// pareamento que a compactação fez. Um resultado curto demais para o corte fica como estava e não
/// entra no marcador.
fn marker(
    messages: &[trama_jev::Message],
    result: &CompactResult,
    options: &CompactOptions,
) -> CompactionContent {
    let preserve = trama_jev::resolve_options(options).preserve_recent_messages;
    let calls: HashMap<String, trama_jev::ToolCall> =
        trama_jev::collect_tool_calls(messages, preserve)
            .into_iter()
            .map(|call| (call.id.clone(), call))
            .collect();
    let before = results(messages);
    let after = results(&result.messages);
    let mut removed = Vec::new();
    let mut truncated = Vec::new();
    let decided = result
        .decisions
        .iter()
        .filter_map(|decision| Some((calls.get(&decision.id)?, decision.action)));
    for (call, action) in decided {
        let id = call.tool_use_id.as_str();
        match action {
            CallAction::DropCall => removed.push(RemovedCall {
                tool_use_id: call.tool_use_id.clone(),
                tool: call.tool.clone(),
            }),
            CallAction::DropResult => {
                let content = after.get(id).copied();
                if let Some(content) = content.filter(|text| before.get(id) != Some(text)) {
                    truncated.push(TruncatedCall {
                        tool_use_id: call.tool_use_id.clone(),
                        tool: call.tool.clone(),
                        content: content.to_owned(),
                    });
                }
            }
            CallAction::Keep => {}
        }
    }
    CompactionContent::Jev { removed, truncated }
}

/// O texto de cada resultado, pelo `tool_use_id`.
fn results(messages: &[trama_jev::Message]) -> HashMap<&str, &str> {
    messages
        .iter()
        .flat_map(|message| message.tool_results.iter().flatten())
        .map(|result| (result.tool_use_id.as_str(), result.text.as_str()))
        .collect()
}
