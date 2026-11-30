//! O trait de provider e o request que ele recebe.

use std::fmt;
use std::str::FromStr;

use serde::{Serialize, Serializer};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use trama_core::{CacheTtl, ContentBlock, Message, NativeCompaction, Purpose, ThreadId};

use crate::{Effort, EventStream, ModelsFuture};

/// Um serviço de modelo que responde a um turno.
pub trait Provider: Send + Sync {
    /// Os modelos que o provider oferece, pela listagem dele, com o que cada um suporta.
    fn models(&self) -> ModelsFuture<'_>;

    /// Manda o request ao provider e devolve a resposta aos pedaços.
    ///
    /// Nada falha aqui: erros de rede, de status ou de leitura chegam no fim do stream, como
    /// falha, depois das repetições que a política de retry fizer. Quando `cancel` dispara,
    /// inclusive durante a espera de uma repetição, o stream descarta a conexão e termina como
    /// cancelado.
    ///
    /// Precisa ser chamado dentro de um runtime tokio.
    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream;
}

/// Como o provider trata um request. O propósito no registro de uso é o [`Purpose`].
///
/// Nos providers que têm WebSocket ou headers de intenção, decide se o WebSocket é pulado e o que
/// vai nesses headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Intent {
    /// Um turno da conversa com o agente.
    #[default]
    Conversation,
    /// O resumo de uma thread.
    Summary,
    /// A mensagem de um commit.
    CommitMessage,
}

impl Intent {
    /// Como o provider trata um request com o propósito `purpose`: os pedidos auxiliares vão como
    /// resumo, salvo a mensagem de commit.
    pub const fn of(purpose: Purpose) -> Self {
        match purpose {
            Purpose::Conversation => Self::Conversation,
            Purpose::CommitMessage => Self::CommitMessage,
            Purpose::Title
            | Purpose::HookPrompt
            | Purpose::CompactionSummary
            | Purpose::Jev
            | Purpose::AutoTag
            | Purpose::TurnSummary
            | Purpose::PaletteAsk => Self::Summary,
        }
    }
}

/// O que um provider recebe para responder.
///
/// O JSON do request, que dá a estimativa de tokens, leva o que o modelo lê; a thread e o
/// propósito ficam de fora.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Request {
    /// Id do modelo no provider.
    pub model: String,
    /// O system prompt.
    pub system: Option<String>,
    /// As mensagens do transcript, em ordem.
    #[serde(serialize_with = "transcript")]
    pub messages: Vec<Message>,
    /// As tools que o modelo pode chamar.
    pub tools: Vec<ToolDefinition>,
    /// Se o modelo pode chamar as tools.
    pub tool_choice: ToolChoice,
    /// O limite de tokens da resposta.
    pub max_output_tokens: u32,
    /// O raciocínio que o request pede; o do modelo sai de [`crate::Model::thinking_with`] e, com
    /// o raciocínio desligado, de [`crate::Model::thinking_off`].
    pub thinking: Thinking,
    /// A thread do request. Reaproveita a conexão do provider e vai nos headers que pedem thread.
    #[serde(skip)]
    pub thread: Option<ThreadId>,
    /// Para que serve o request no registro de uso (J19, J24); decide também como o provider o
    /// trata ([`Request::intent`]).
    #[serde(skip)]
    pub purpose: Purpose,
    /// O cache do prompt que o request pede; sem política, o corpo sai sem marcador de cache.
    /// Fica fora do JSON da estimativa: o marcador não muda o que o modelo lê.
    #[serde(skip)]
    pub prompt_cache: Option<PromptCache>,
    /// As repetições já consumidas pela rodada, quando o runtime reconstrói o request depois
    /// de executar tools. Uma rodada nova começa em zero.
    #[serde(skip)]
    pub retry_attempts: u32,
    /// O começo da conversa que uma compactação nativa já trocou, que vai antes das `messages`.
    /// Só os providers da API que o produziu o mandam.
    pub compacted: Option<NativeCompaction>,
    /// Pede a compactação nativa quando a entrada chegar a este número de tokens (H18). Os
    /// providers sem compactação nativa ignoram o pedido.
    #[serde(skip)]
    pub compact_at: Option<u64>,
}

impl Request {
    /// Um request de conversa, sem system prompt, sem tools, sem thinking e sem thread.
    pub fn new(model: impl Into<String>, messages: Vec<Message>, max_output_tokens: u32) -> Self {
        Self {
            model: model.into(),
            system: None,
            messages,
            tools: Vec::new(),
            tool_choice: ToolChoice::default(),
            max_output_tokens,
            thinking: Thinking::Unrequested,
            thread: None,
            purpose: Purpose::default(),
            prompt_cache: None,
            retry_attempts: 0,
            compacted: None,
            compact_at: None,
        }
    }

    /// Como o provider trata o request, pelo propósito dele.
    pub const fn intent(&self) -> Intent {
        Intent::of(self.purpose)
    }

    /// A estimativa local dos tokens de entrada, sem falar com o provider: os bytes do JSON do
    /// request divididos por 4, arredondando para cima, como na referência (F12).
    pub fn estimated_input_tokens(&self) -> u64 {
        let bytes = serde_json::to_vec(self).map_or(0, |json| json.len());
        (bytes as u64).div_ceil(4)
    }
}

/// O cache do prompt que um request pede (J13, J14, J34): o TTL e onde vão os marcadores.
///
/// A família Messages põe os marcadores pelo modo; a Responses manda a `prompt_cache_key` da thread
/// e do modelo, menos no Copilot. Os outros adapters ignoram a política.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PromptCache {
    /// Quanto o cache gravado dura.
    pub ttl: CacheTtl,
    /// Onde vão os marcadores.
    pub mode: CacheMode,
}

impl PromptCache {
    /// O `cache_control` com o TTL, o mesmo na Messages e no `OpenRouter`: o de 5 min vai sem
    /// `ttl`, o padrão da API, para os serviços compatíveis que não conhecem o campo.
    pub(crate) fn marker(self) -> Value {
        match self.ttl {
            CacheTtl::FiveMinutes => json!({ "type": "ephemeral" }),
            CacheTtl::OneHour => json!({ "type": "ephemeral", "ttl": self.ttl.as_str() }),
        }
    }
}

/// Onde os marcadores de cache vão no request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CacheMode {
    /// O cache automático da Anthropic: o marcador no topo do request, no system e na última
    /// tool.
    Top,
    /// O marcador explícito só no último bloco da última mensagem, como os providers custom que
    /// não têm o cache automático.
    Explicit,
}

/// As mensagens no JSON do request: o papel e os blocos de cada uma.
fn transcript<S: Serializer>(messages: &[Message], serializer: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Entry<'a> {
        role: &'static str,
        content: &'a [ContentBlock],
    }
    serializer.collect_seq(messages.iter().map(|message| Entry {
        role: message.role.as_str(),
        content: &message.content,
    }))
}

/// O raciocínio que um request pede ao modelo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Thinking {
    /// O request não fala de raciocínio: vale o padrão da API, que pode raciocinar, como a `OpenAI`,
    /// ou não, como a Anthropic.
    #[default]
    Unrequested,
    /// Pede para o modelo não raciocinar, no modelo que aceita ([`crate::Model::thinking_off`]):
    /// o esforço `none` da `OpenAI`. Nas APIs sem esse pedido, vale como
    /// [`Thinking::Unrequested`].
    Disabled,
    /// Raciocínio com um orçamento fixo de tokens.
    Budget { tokens: u32 },
    /// Raciocínio adaptativo, com o esforço quando há um; sem esforço, vale o padrão do modelo.
    Adaptive { effort: Option<Effort> },
}

/// Uma tool que o modelo pode chamar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolDefinition {
    /// O nome com que o modelo chama a tool.
    pub name: String,
    /// O que a tool faz, para o modelo decidir quando chamá-la.
    pub description: String,
    /// O JSON Schema do input.
    pub input_schema: Value,
}

impl ToolDefinition {
    /// Uma tool de input livre: o modelo manda texto, não um objeto JSON, como o patch do
    /// `apply_patch` (H12). Só vai a um modelo que aceita tool call livre
    /// ([`crate::Model::freeform_tools`]); a chamada chega com o texto como input.
    pub fn freeform(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema: serde_json::json!({ "type": "string" }),
        }
    }

    /// Se o input da tool é texto livre, e não um objeto JSON.
    pub fn is_freeform(&self) -> bool {
        self.input_schema.get("type").and_then(Value::as_str) == Some("string")
    }
}

/// Se o modelo pode chamar as tools do request (F14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoice {
    /// O modelo decide se chama alguma.
    #[default]
    Auto,
    /// O modelo não chama nenhuma, mesmo com as tools no request.
    None,
}

impl ToolChoice {
    /// O nome do valor, como nas APIs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
        }
    }
}

impl fmt::Display for ToolChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ToolChoice {
    type Err = UnsupportedToolChoice;

    /// Lê `auto` ou `none`. Os outros valores das APIs (`any`, `tool`, `required`) são recusados.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "auto" => Ok(Self::Auto),
            "none" => Ok(Self::None),
            other => Err(UnsupportedToolChoice(other.to_owned())),
        }
    }
}

/// Um `tool_choice` que o Trama não aceita, com o valor recusado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedToolChoice(pub String);

impl fmt::Display for UnsupportedToolChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "tool_choice `{}` não é aceito: use `auto` ou `none`",
            self.0
        )
    }
}

impl std::error::Error for UnsupportedToolChoice {}
