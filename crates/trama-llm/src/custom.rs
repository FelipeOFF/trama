//! Os providers custom: um endereço próprio que fala Chat Completions, Responses ou Messages
//! (F17), com os presets dos serviços conhecidos.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::chat::ChatCompletions;
use crate::credentials::Credentials;
use crate::request_credential::RequestCredential;
use crate::{Anthropic, EventStream, ModelsFuture, OpenAi, Provider, Request, RetryPolicy};

pub use crate::headers::InvalidHeader;

/// A API que um provider custom fala.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CustomApi {
    /// A Chat Completions da `OpenAI`, a dos serviços compatíveis.
    ChatCompletions,
    /// A Responses da `OpenAI`.
    Responses,
    /// A Messages da Anthropic.
    Messages,
}

/// Um serviço conhecido, com o endereço e a variável de ambiente da chave dele.
///
/// Não são providers próprios: um preset só preenche um provider custom, que fala Chat
/// Completions, como na referência.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preset {
    Ollama,
    LmStudio,
    LiteLlm,
    DeepSeek,
    Mistral,
    ZAi,
    XAi,
    Baseten,
}

impl Preset {
    /// Todos os presets, na ordem em que aparecem para a pessoa.
    pub const ALL: [Self; 8] = [
        Self::Ollama,
        Self::LmStudio,
        Self::LiteLlm,
        Self::DeepSeek,
        Self::Mistral,
        Self::ZAi,
        Self::XAi,
        Self::Baseten,
    ];

    /// O nome do serviço, para mostrar.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama",
            Self::LmStudio => "LM Studio",
            Self::LiteLlm => "LiteLLM",
            Self::DeepSeek => "DeepSeek",
            Self::Mistral => "Mistral",
            Self::ZAi => "z.ai",
            Self::XAi => "xAI",
            Self::Baseten => "Baseten",
        }
    }

    /// O endereço base padrão do serviço.
    pub const fn base_url(self) -> &'static str {
        match self {
            Self::Ollama => "http://localhost:11434/v1",
            Self::LmStudio => "http://localhost:1234/v1",
            Self::LiteLlm => "http://localhost:4000",
            Self::DeepSeek => "https://api.deepseek.com/v1",
            Self::Mistral => "https://api.mistral.ai/v1",
            Self::ZAi => "https://api.z.ai/api/paas/v4",
            Self::XAi => "https://api.x.ai/v1",
            Self::Baseten => "https://inference.baseten.co/v1",
        }
    }

    /// A variável de ambiente da chave, que passa na frente da chave guardada (F19).
    pub const fn env_var(self) -> &'static str {
        self.variables()[0]
    }

    /// O preset de um endereço conhecido, como na referência: pelo host dos serviços na nuvem e,
    /// em `localhost`, pela porta padrão dos servidores locais.
    pub fn from_url(url: &str) -> Option<Self> {
        let url = reqwest::Url::parse(url).ok()?;
        if !matches!(url.scheme(), "http" | "https") {
            return None;
        }
        let preset = match url.host_str()? {
            "ollama.com" => Self::Ollama,
            "api.deepseek.com" => Self::DeepSeek,
            "api.mistral.ai" => Self::Mistral,
            "api.z.ai" => Self::ZAi,
            "api.x.ai" => Self::XAi,
            "inference.baseten.co" => Self::Baseten,
            "localhost" | "127.0.0.1" => return Self::local_port(url.port()),
            _ => return None,
        };
        Some(preset)
    }

    const fn local_port(port: Option<u16>) -> Option<Self> {
        match port {
            Some(11434) => Some(Self::Ollama),
            Some(1234) => Some(Self::LmStudio),
            Some(4000) => Some(Self::LiteLlm),
            _ => None,
        }
    }

    /// As variáveis da chave, na forma que a resolução das credenciais lê.
    pub const fn variables(self) -> &'static [&'static str] {
        match self {
            Self::Ollama => &["OLLAMA_API_KEY"],
            Self::LmStudio => &["LM_API_TOKEN"],
            Self::LiteLlm => &["LITELLM_API_KEY"],
            Self::DeepSeek => &["DEEPSEEK_API_KEY"],
            Self::Mistral => &["MISTRAL_API_KEY"],
            Self::ZAi => &["ZAI_API_KEY"],
            Self::XAi => &["XAI_API_KEY"],
            Self::Baseten => &["BASETEN_API_KEY"],
        }
    }
}

/// Um provider custom, com o id que a pessoa deu a ele.
#[derive(Clone)]
pub struct CustomProvider {
    id: String,
    /// O serviço conhecido do provider, que dá a variável de ambiente da chave.
    preset: Option<Preset>,
    api: Api,
}

/// O adapter da API do provider.
#[derive(Clone)]
enum Api {
    Chat(ChatCompletions),
    /// O adapter da `OpenAI`, sem o que só vale na `OpenAI`.
    Responses(OpenAi),
    Messages(Anthropic),
}

impl CustomProvider {
    /// Um provider custom em `base_url`, sem chave.
    ///
    /// O endereço base é o que vem antes do caminho da API: com a versão na Chat Completions e na
    /// Responses (`…/v1`), sem ela na Messages. Num endereço conhecido ([`Preset::from_url`]), a
    /// chave lê a variável de ambiente daquele preset.
    pub fn new(id: impl Into<String>, base_url: impl Into<String>, api: CustomApi) -> Self {
        let id = id.into();
        let base_url = base_url.into();
        let preset = Preset::from_url(&base_url);
        let api = match api {
            CustomApi::ChatCompletions => Api::Chat(ChatCompletions::new(
                id.clone(),
                base_url,
                RequestCredential::None,
            )),
            CustomApi::Responses => {
                Api::Responses(OpenAi::compatible(base_url, RequestCredential::None))
            }
            CustomApi::Messages => Api::Messages(
                Anthropic::with_credential(RequestCredential::None).with_base_url(base_url),
            ),
        };
        Self { id, preset, api }
    }

    /// Um provider custom com o endereço e a API do preset, sem chave.
    pub fn from_preset(id: impl Into<String>, preset: Preset) -> Self {
        Self {
            preset: Some(preset),
            // Todos os serviços dos presets falam a Chat Completions.
            ..Self::new(id, preset.base_url(), CustomApi::ChatCompletions)
        }
    }

    /// Um preset descoberto no loopback. O chat usa o mesmo destino direto da sondagem.
    pub fn from_local_preset(id: impl Into<String>, preset: Preset, port: u16) -> Self {
        let id = id.into();
        Self {
            api: Api::Chat(ChatCompletions::on_loopback(id.clone(), port)),
            id,
            preset: Some(preset),
        }
    }

    /// Resolve a chave para o endereço de cada request. Antes de vincular a chave à URL, vale
    /// a variável do preset e depois a chave legada. Um provider sem vínculo nem chave pode
    /// mandar requests anônimos.
    #[must_use]
    pub fn with_credentials(self, credentials: Arc<Credentials>) -> Self {
        self.with_scoped_credentials(credentials, true)
    }

    /// Limits older, unbound credentials to the endpoint configured by the instance.
    #[must_use]
    pub fn with_scoped_credentials(
        mut self,
        credentials: Arc<Credentials>,
        allow_legacy: bool,
    ) -> Self {
        let credential = RequestCredential::Custom {
            credentials,
            id: self.id.clone(),
            variables: self.preset.map_or(&[], Preset::variables),
            allow_legacy,
        };
        self.set_credential(credential);
        self
    }

    /// Troca o endereço base, como o de um servidor local em outra porta. O preset continua o
    /// mesmo.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.api = match self.api {
            Api::Chat(mut chat) => {
                chat.set_base_url(base_url.into());
                Api::Chat(chat)
            }
            Api::Responses(openai) => Api::Responses(openai.with_base_url(base_url)),
            Api::Messages(anthropic) => Api::Messages(anthropic.with_base_url(base_url)),
        };
        self
    }

    /// Manda `api_key` em cada request.
    #[must_use]
    pub fn with_api_key(mut self, api_key: impl Into<String>) -> Self {
        self.set_credential(RequestCredential::Key(api_key.into()));
        self
    }

    /// Acrescenta um header aos requests. Um valor com `{thread_id}` leva a thread do request no
    /// lugar da variável, e o header não vai num request sem thread.
    pub fn with_header(mut self, name: &str, value: &str) -> Result<Self, InvalidHeader> {
        match &mut self.api {
            Api::Chat(chat) => chat.add_header(name, value)?,
            Api::Responses(openai) => openai.add_header(name, value)?,
            Api::Messages(anthropic) => anthropic.add_header(name, value)?,
        }
        Ok(self)
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    #[must_use]
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.api = match self.api {
            Api::Chat(mut chat) => {
                chat.set_connect_timeout(connect_timeout);
                Api::Chat(chat)
            }
            Api::Responses(openai) => Api::Responses(openai.with_connect_timeout(connect_timeout)),
            Api::Messages(anthropic) => {
                Api::Messages(anthropic.with_connect_timeout(connect_timeout))
            }
        };
        self
    }

    /// Troca a política de retry.
    #[must_use]
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.api = match self.api {
            Api::Chat(mut chat) => {
                chat.set_retry(retry);
                Api::Chat(chat)
            }
            Api::Responses(openai) => Api::Responses(openai.with_retry(retry)),
            Api::Messages(anthropic) => Api::Messages(anthropic.with_retry(retry)),
        };
        self
    }
}

impl CustomProvider {
    fn set_credential(&mut self, credential: RequestCredential) {
        match &mut self.api {
            Api::Chat(chat) => chat.set_credential(credential),
            Api::Responses(openai) => openai.set_credential(credential),
            Api::Messages(anthropic) => anthropic.set_credential(credential),
        }
    }
}

impl fmt::Debug for CustomProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A chave fica fora do Debug para não vazar em log.
        f.debug_struct("CustomProvider")
            .field("id", &self.id)
            .field("preset", &self.preset)
            .finish_non_exhaustive()
    }
}

impl Provider for CustomProvider {
    fn models(&self) -> ModelsFuture<'_> {
        match &self.api {
            Api::Chat(chat) => Box::pin(chat.models()),
            Api::Responses(openai) => openai.models(),
            Api::Messages(anthropic) => anthropic.models(),
        }
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        match &self.api {
            Api::Chat(chat) => chat.stream(request, cancel),
            Api::Responses(openai) => openai.stream(request, cancel),
            Api::Messages(anthropic) => anthropic.stream(request, cancel),
        }
    }
}
