//! O registro de providers (H02): o id do provider do modelo vira um provider pronto, com as
//! credenciais da instância e os endereços das settings.
//!
//! Os providers da M3a têm ids fixos. A seção `providers.<id>` das settings troca os endereços
//! deles, como o de um proxy, e recusa a `api`, o `preset` e os `headers` (H49); um id que não é
//! de um provider da M3a declara um provider custom, com um `preset` ou com a `api` e o
//! `base_url`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value};
use trama_llm::chatgpt::ChatGptLogin;
use trama_llm::copilot::{GitHub, Login};
use trama_llm::credentials::{Credentials, ProviderId};
use trama_llm::custom::{CustomApi, CustomProvider, Preset};
use trama_llm::grok::GrokLogin;
use trama_llm::opencode::Plan;
use trama_llm::{Anthropic, Copilot, Gemini, OpenAi, OpenCode, OpenRouter, Provider, anthropic};

use crate::model::{DEFAULT_MODEL, DEFAULT_PROVIDER, ModelSpec};
use crate::options::{EnvLookup, SharedKeys};
use crate::{Instance, RuntimeError, Settings, SettingsError, credentials};

/// A variável que troca o endereço da API da Anthropic, como nos SDKs dela: um proxy, um gateway
/// ou o servidor local dos testes. Passa na frente das settings.
const ANTHROPIC_BASE_URL: &str = "ANTHROPIC_BASE_URL";

/// A seção das settings com a configuração de cada provider.
pub const SECTION: &str = "providers";

/// Os providers da M3a, na ordem em que o modelo padrão os procura (H17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Builtin {
    Anthropic,
    OpenAi,
    ChatGpt,
    Google,
    Grok,
    Copilot,
    OpenRouter,
    OpenCodeGo,
    OpenCodeZen,
}

impl Builtin {
    const ALL: [Self; 9] = [
        Self::Anthropic,
        Self::OpenAi,
        Self::ChatGpt,
        Self::Google,
        Self::Grok,
        Self::Copilot,
        Self::OpenRouter,
        Self::OpenCodeGo,
        Self::OpenCodeZen,
    ];

    /// O id com que o provider aparece no modelo, `provider/model-id`.
    const fn id(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::ChatGpt => "chatgpt",
            Self::Google => "google",
            Self::Grok => "grok",
            Self::Copilot => "copilot",
            Self::OpenRouter => "openrouter",
            Self::OpenCodeGo => "opencode-go",
            Self::OpenCodeZen => "opencode",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|builtin| builtin.id() == id)
    }

    /// Se o provider aceita um pedido auxiliar, como o do título da thread (H19): todos menos a
    /// assinatura do `ChatGPT`.
    const fn accepts_auxiliary(self) -> bool {
        !matches!(self, Self::ChatGpt)
    }

    /// O dono da credencial do provider.
    const fn credential(self) -> ProviderId {
        match self {
            Self::Anthropic => ProviderId::Anthropic,
            Self::OpenAi => ProviderId::OpenAi,
            Self::ChatGpt => ProviderId::ChatGpt,
            Self::Google => ProviderId::Google,
            Self::Grok => ProviderId::Grok,
            Self::Copilot => ProviderId::Copilot,
            Self::OpenRouter => ProviderId::OpenRouter,
            Self::OpenCodeGo => ProviderId::OpenCodeGo,
            Self::OpenCodeZen => ProviderId::OpenCodeZen,
        }
    }

    /// O modelo padrão do provider, na tabela local (H17).
    const fn default_model(self) -> &'static str {
        match self {
            Self::Anthropic | Self::OpenCodeZen => DEFAULT_MODEL,
            Self::OpenAi | Self::ChatGpt => "gpt-5.6-sol",
            Self::Google => "gemini-3.1-pro-preview",
            Self::Grok => "grok-4.6",
            Self::Copilot => "claude-opus-5.5",
            Self::OpenRouter => "anthropic/claude-opus-5.5",
            Self::OpenCodeGo => "kimi-k3",
        }
    }
}

/// O que as settings dizem de um provider: os endereços de um provider da M3a, ou a API, o preset
/// e os headers de um provider custom.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    api: Option<ApiName>,
    preset: Option<PresetName>,
    base_url: Option<String>,
    websocket_url: Option<String>,
    catalog_url: Option<String>,
    usage_url: Option<String>,
    issuer: Option<String>,
    github_url: Option<String>,
    github_api_url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ApiName {
    ChatCompletions,
    Responses,
    Messages,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PresetName {
    Ollama,
    LmStudio,
    #[serde(rename = "litellm")]
    LiteLlm,
    #[serde(rename = "deepseek")]
    DeepSeek,
    Mistral,
    #[serde(rename = "zai")]
    ZAi,
    #[serde(rename = "xai")]
    XAi,
    Baseten,
}

impl PresetName {
    const fn preset(self) -> Preset {
        match self {
            Self::Ollama => Preset::Ollama,
            Self::LmStudio => Preset::LmStudio,
            Self::LiteLlm => Preset::LiteLlm,
            Self::DeepSeek => Preset::DeepSeek,
            Self::Mistral => Preset::Mistral,
            Self::ZAi => Preset::ZAi,
            Self::XAi => Preset::XAi,
            Self::Baseten => Preset::Baseten,
        }
    }
}

/// As chaves de `providers.<id>` que só valem num provider custom (H49).
const CUSTOM_ONLY: [&str; 3] = ["api", "preset", "headers"];

/// Os problemas de um arquivo de settings que dá a um provider da M3a uma chave que só vale num
/// provider custom (H49), cada um com a chave e o arquivo. `null` só apaga a chave e vale.
pub fn builtin_problems(values: &Map<String, Value>, file: &Path) -> Vec<SettingsError> {
    let Some(Value::Object(section)) = values.get(SECTION) else {
        return Vec::new();
    };
    section
        .iter()
        .filter(|(id, _)| Builtin::from_id(id).is_some())
        .filter_map(|(id, provider)| provider.as_object().map(|provider| (id, provider)))
        .flat_map(|(id, provider)| {
            CUSTOM_ONLY
                .into_iter()
                .filter(|name| provider.get(*name).is_some_and(|value| !value.is_null()))
                .map(move |name| {
                    SettingsError::invalid(
                        &format!("{SECTION}.{id}.{name}"),
                        Some(file),
                        format!(
                            "o provider `{id}` é da M3a e só troca os endereços; `api`, `preset` \
                             e `headers` só valem num provider custom"
                        ),
                    )
                })
        })
        .collect()
}

/// Se `id` é um provider: um da M3a ou um custom das settings.
pub fn exists(id: &str, settings: &Settings) -> bool {
    Builtin::from_id(id).is_some() || settings.keys(SECTION).iter().any(|name| name == id)
}

/// Se o provider `id` aceita um pedido auxiliar, como o do título da thread (H19). A assinatura do
/// `ChatGPT` e os providers custom não aceitam.
pub fn accepts_auxiliary(id: &str) -> bool {
    Builtin::from_id(id).is_some_and(Builtin::accepts_auxiliary)
}

/// Os providers da instância, com as credenciais dela.
pub struct Providers {
    credentials: Arc<Credentials>,
    env: EnvLookup,
}

impl fmt::Debug for Providers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Providers")
            .field("credentials", &self.credentials)
            .finish_non_exhaustive()
    }
}

impl Providers {
    /// Os providers com as credenciais guardadas no diretório da instância, cifradas com a chave
    /// de `keys`, as variáveis de `env` na frente delas e as chaves que o CLI do `OpenCode` guarda
    /// em `home`.
    pub fn new(instance: &Instance, env: EnvLookup, keys: SharedKeys, home: Option<&Path>) -> Self {
        Self {
            credentials: Arc::new(credentials::for_instance(instance, &env, keys, home)),
            env,
        }
    }

    /// O modelo padrão do primeiro provider da M3a com credencial (H17); sem nenhum, o da
    /// Anthropic, cujo turno termina pedindo a chave.
    pub async fn default_model(&self) -> ModelSpec {
        match self.first_with_credential(|_| true).await {
            Some(builtin) => ModelSpec::new(builtin.id(), builtin.default_model()),
            None => ModelSpec::new(DEFAULT_PROVIDER, DEFAULT_MODEL),
        }
    }

    /// O modelo padrão do primeiro provider da M3a com credencial que aceita pedido auxiliar
    /// (H19), se há um.
    pub async fn auxiliary_default(&self) -> Option<ModelSpec> {
        self.first_with_credential(Builtin::accepts_auxiliary)
            .await
            .map(|builtin| ModelSpec::new(builtin.id(), builtin.default_model()))
    }

    /// O primeiro provider da M3a, na ordem do modelo padrão, que `accepted` aceita e tem
    /// credencial.
    async fn first_with_credential(&self, accepted: fn(Builtin) -> bool) -> Option<Builtin> {
        let credentials = Arc::clone(&self.credentials);
        tokio::task::spawn_blocking(move || {
            Builtin::ALL
                .into_iter()
                .filter(|builtin| accepted(*builtin))
                .find(|builtin| matches!(credentials.resolve(&builtin.credential()), Ok(Some(_))))
        })
        .await
        .ok()
        .flatten()
    }

    /// O provider com este id, pronto para o turno.
    pub fn build(&self, id: &str, settings: &Settings) -> Result<Arc<dyn Provider>, RuntimeError> {
        let key = format!("{SECTION}.{id}");
        let builtin = Builtin::from_id(id);
        if !exists(id, settings) {
            return Err(RuntimeError::UnknownProvider {
                provider: id.to_owned(),
            });
        }
        let section: Section = settings
            .get_at(&[SECTION, id])
            .map_err(RuntimeError::from)?
            .unwrap_or_default();
        Ok(match builtin {
            Some(builtin) => self.builtin(builtin, section),
            None => self.custom(id, &key, section)?,
        })
    }

    fn builtin(&self, builtin: Builtin, section: Section) -> Arc<dyn Provider> {
        match builtin {
            Builtin::Anthropic => self.anthropic(section),
            Builtin::OpenAi => self.openai(section),
            Builtin::ChatGpt => self.chatgpt(section),
            Builtin::Google => {
                let gemini = Gemini::from_credentials(self.credentials());
                Arc::new(with(gemini, section.base_url, Gemini::with_base_url))
            }
            Builtin::Grok => self.grok(section),
            Builtin::Copilot => self.copilot(section),
            Builtin::OpenRouter => {
                let openrouter = OpenRouter::from_credentials(self.credentials());
                Arc::new(with(
                    openrouter,
                    section.base_url,
                    OpenRouter::with_base_url,
                ))
            }
            Builtin::OpenCodeGo => self.opencode(Plan::Go, section),
            Builtin::OpenCodeZen => self.opencode(Plan::Zen, section),
        }
    }

    /// As credenciais da instância, com as variáveis de ambiente na frente.
    pub fn credentials(&self) -> Arc<Credentials> {
        Arc::clone(&self.credentials)
    }

    fn anthropic(&self, section: Section) -> Arc<dyn Provider> {
        let base_url = (self.env)(ANTHROPIC_BASE_URL)
            .filter(|url| !url.trim().is_empty())
            .or(section.base_url);
        Arc::new(
            Anthropic::from_credentials(self.credentials())
                .with_base_url(base_url.as_deref().unwrap_or(anthropic::DEFAULT_BASE_URL)),
        )
    }

    fn openai(&self, section: Section) -> Arc<dyn Provider> {
        let env = Arc::clone(&self.env);
        let openai = OpenAi::from_credentials(self.credentials()).with_env(move |name| env(name));
        let openai = with(openai, section.base_url, OpenAi::with_base_url);
        let openai = with(openai, section.websocket_url, OpenAi::with_websocket_url);
        Arc::new(with(openai, section.catalog_url, OpenAi::with_catalog_url))
    }

    fn chatgpt(&self, section: Section) -> Arc<dyn Provider> {
        let login = with(
            ChatGptLogin::new(self.credentials()),
            section.issuer,
            ChatGptLogin::with_issuer,
        );
        let env = Arc::clone(&self.env);
        let chatgpt = login.provider().with_env(move |name| env(name));
        let chatgpt = with(chatgpt, section.base_url, |chatgpt, url| {
            chatgpt.with_base_url(url)
        });
        Arc::new(with(chatgpt, section.websocket_url, |chatgpt, url| {
            chatgpt.with_websocket_url(url)
        }))
    }

    fn grok(&self, section: Section) -> Arc<dyn Provider> {
        let login = with(
            GrokLogin::new(self.credentials()),
            section.issuer,
            GrokLogin::with_issuer,
        );
        Arc::new(with(login.provider(), section.base_url, |grok, url| {
            grok.with_base_url(url)
        }))
    }

    fn copilot(&self, section: Section) -> Arc<dyn Provider> {
        let login = Login::new(self.credentials());
        let login = if section.github_url.is_some() || section.github_api_url.is_some() {
            let dotcom = GitHub::dotcom();
            let web = section
                .github_url
                .unwrap_or_else(|| dotcom.web_url().to_owned());
            let api = section
                .github_api_url
                .unwrap_or_else(|| dotcom.api_url().to_owned());
            login.with_github(GitHub::at(web, api))
        } else {
            login
        };
        Arc::new(Copilot::new(login))
    }

    fn opencode(&self, plan: Plan, section: Section) -> Arc<dyn Provider> {
        let opencode = OpenCode::from_credentials(plan, self.credentials());
        let opencode = with(opencode, section.base_url, OpenCode::with_base_url);
        let opencode = with(opencode, section.usage_url, OpenCode::with_usage_url);
        Arc::new(with(
            opencode,
            section.catalog_url,
            OpenCode::with_catalog_url,
        ))
    }

    /// Um provider custom: o preset, com o endereço dele ou o das settings, ou a API no endereço
    /// das settings, mais os headers.
    fn custom(
        &self,
        id: &str,
        key: &str,
        section: Section,
    ) -> Result<Arc<dyn Provider>, RuntimeError> {
        let custom = match (section.preset, section.api, section.base_url) {
            (Some(preset), _, base_url) => with(
                CustomProvider::from_preset(id, preset.preset()),
                base_url,
                CustomProvider::with_base_url,
            ),
            (None, Some(api), Some(base_url)) => CustomProvider::new(id, base_url, custom_api(api)),
            (None, ..) => {
                return Err(SettingsError::invalid(
                    key,
                    None,
                    "um provider custom precisa de `preset` ou de `api` com `base_url`",
                )
                .into());
            }
        };
        let mut custom = custom.with_credentials(self.credentials());
        for (name, value) in &section.headers {
            custom = custom
                .with_header(name, value)
                .map_err(|error| SettingsError::invalid(key, None, error.to_string()))?;
        }
        Ok(Arc::new(custom))
    }
}

const fn custom_api(api: ApiName) -> CustomApi {
    match api {
        ApiName::ChatCompletions => CustomApi::ChatCompletions,
        ApiName::Responses => CustomApi::Responses,
        ApiName::Messages => CustomApi::Messages,
    }
}

/// `provider` com o valor aplicado por `apply`, quando há um.
fn with<P>(provider: P, value: Option<String>, apply: impl FnOnce(P, String) -> P) -> P {
    match value {
        Some(value) => apply(provider, value),
        None => provider,
    }
}
