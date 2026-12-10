//! O registro de providers (H02): o id do provider do modelo vira um provider pronto, com as
//! credenciais da instância e os endereços das settings.
//!
//! Os providers da M3a têm ids fixos. A seção `providers.<id>` das settings troca os endereços
//! deles, como o de um proxy, e recusa a `api`, o `preset` e os `headers` (H49); um id que não é
//! de um provider da M3a declara um provider custom, com um `preset` ou com a `api` e o
//! `base_url`.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::BuildHasher;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use serde_json::{Map, Value};
use trama_core::CacheTtl;
use trama_llm::chatgpt::ChatGptLogin;
use trama_llm::copilot::{GitHub, Login};
use trama_llm::credentials::{
    CredentialError, Credentials, ProviderId, Resolved, credential_env_vars,
};
use trama_llm::custom::{CustomApi, CustomProvider, Preset};
use trama_llm::grok::GrokLogin;
use trama_llm::opencode::Plan;
use trama_llm::{
    Anthropic, Api, CacheMode, Copilot, Gemini, Model, OpenAi, OpenCode, OpenRouter, PromptCache,
    Provider, anthropic,
};

use crate::auth::{
    CHATGPT_ISSUER_VAR, GITHUB_API_URL_VAR, GITHUB_URL_VAR, GROK_ISSUER_VAR, nonempty_var,
};
use crate::instance_events::{InstanceEvent, InstanceEvents};
use crate::local_servers::{self, LocalServer, LocalServerState, LocalServerStatus};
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

    /// The name the reference shows for the provider, as a source of the model selector (#226).
    const fn name(self) -> &'static str {
        match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
            Self::ChatGpt => "ChatGPT Subscription",
            Self::Google => "Google AI",
            Self::Grok => "Grok",
            Self::Copilot => "GitHub Copilot Chat",
            Self::OpenRouter => "OpenRouter",
            Self::OpenCodeGo => "OpenCode Go",
            Self::OpenCodeZen => "OpenCode Zen",
        }
    }

    /// O vendor dos modelos do provider, quando ele só serve os do próprio dono; `None` nos que
    /// revendem modelos de outros, como o `OpenCode`, o Copilot e o `OpenRouter`.
    const fn vendor(self) -> Option<&'static str> {
        match self {
            Self::Anthropic => Some("anthropic"),
            Self::OpenAi | Self::ChatGpt => Some("openai"),
            Self::Google => Some("google"),
            Self::Grok => Some("xai"),
            Self::Copilot | Self::OpenRouter | Self::OpenCodeGo | Self::OpenCodeZen => None,
        }
    }

    /// Se o acesso é por assinatura, em que o custo é o equivalente em API (J22).
    const fn is_subscription(self) -> bool {
        match self {
            Self::ChatGpt | Self::Copilot | Self::Grok | Self::OpenCodeGo => true,
            Self::Anthropic
            | Self::OpenAi
            | Self::Google
            | Self::OpenRouter
            | Self::OpenCodeZen => false,
        }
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

    /// The credential the provider uses: the subscription's login of the Grok source, else the
    /// xAI key (L181); the one of the provider for the others.
    fn resolve(self, credentials: &Credentials) -> Result<Option<Resolved>, CredentialError> {
        let found = credentials.resolve(&self.credential())?;
        match self {
            Self::Grok if found.is_none() => credentials.resolve(&ProviderId::XAi),
            _ => Ok(found),
        }
    }

    /// O modelo padrão do provider na tabela local, que só vale quando o catálogo falha ou vem
    /// vazio (H51).
    const fn fallback_model(self) -> &'static str {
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

    /// Como achar o padrão na listagem do provider (H51). A família principal é a linha do
    /// modelo da tabela local.
    ///
    /// O catálogo do `ChatGPT` vem pela prioridade dele, o Copilot põe primeiro o padrão que marca
    /// e o `OpenCode` lista na ordem que publica para o plano. A Anthropic lista do mais novo ao
    /// mais antigo, mas o mais novo pode ser de uma linha menor, como o Haiku. As listagens da
    /// `OpenAI`, do Gemini, do Grok e do `OpenRouter` não têm ordem que aponte um padrão.
    const fn rule(self) -> Rule {
        match self {
            Self::Anthropic => Rule::FirstOf(Family::in_line("claude-opus-", "opus")),
            Self::OpenAi => Rule::NewestOf(Family::new("gpt-", None)),
            Self::Google => Rule::NewestOf(Family::new("gemini-", Some("pro"))),
            Self::Grok => Rule::NewestOf(Family::new("grok-", None)),
            Self::OpenRouter => Rule::NewestOf(Family::new("anthropic/claude-opus-", None)),
            Self::ChatGpt | Self::Copilot | Self::OpenCodeGo | Self::OpenCodeZen => Rule::First,
        }
    }

    /// O padrão do catálogo (H51) pela regra do provider, entre os modelos que conversam; sem
    /// nenhum modelo da família, o primeiro da listagem. Num catálogo vazio ou sem modelo que
    /// converse, nenhum.
    fn pick(self, models: Vec<Model>) -> Option<Model> {
        let chat: Vec<Model> = models
            .into_iter()
            .filter(|model| chats(&model.id))
            .collect();
        let index = match self.rule() {
            Rule::First => None,
            Rule::FirstOf(family) => chat.iter().position(|model| family.contains(model)),
            Rule::NewestOf(family) => family.newest(&chat),
        };
        chat.into_iter().nth(index.unwrap_or(0))
    }
}

/// Os trechos do id de um modelo que não conversa, de embedding, imagem, áudio ou moderação, que
/// a listagem de um provider pode trazer junto com os de chat e que não servem de padrão (H51).
const NOT_CHAT: [&str; 8] = [
    "embedding",
    "dall-e",
    "tts",
    "whisper",
    "moderation",
    "transcribe",
    "-image",
    "imagen",
];

/// Se o modelo conversa, pelo id dele.
pub fn chats(id: &str) -> bool {
    !NOT_CHAT.iter().any(|mark| id.contains(mark))
}

/// Como achar o padrão numa listagem (H51).
#[derive(Debug, Clone, Copy)]
enum Rule {
    /// O primeiro da listagem, que vem numa ordem que aponta o padrão.
    First,
    /// O primeiro da família, numa listagem do mais novo ao mais antigo.
    FirstOf(Family),
    /// O de versão maior da família, numa listagem sem ordem.
    NewestOf(Family),
}

/// Uma família de modelos: pelo id, o prefixo antes da versão e, numa família de um nível só, o
/// nível logo depois da versão, como o `pro` de `gemini-3.1-pro-preview`; e a linha, quando a
/// listagem a informa, como o `opus` da Anthropic.
#[derive(Debug, Clone, Copy)]
struct Family {
    prefix: &'static str,
    tier: Option<&'static str>,
    line: Option<&'static str>,
}

impl Family {
    const fn new(prefix: &'static str, tier: Option<&'static str>) -> Self {
        Self {
            prefix,
            tier,
            line: None,
        }
    }

    const fn in_line(prefix: &'static str, line: &'static str) -> Self {
        Self {
            prefix,
            tier: None,
            line: Some(line),
        }
    }

    /// Se o modelo é da família: pela linha, quando a família tem uma e a listagem a informa;
    /// senão, pelo id.
    fn contains(self, model: &Model) -> bool {
        match (self.line, model.line.as_deref()) {
            (Some(wanted), Some(line)) => line == wanted,
            _ => self.version(&model.id).is_some(),
        }
    }

    /// A posição do modelo mais novo da família: o de versão maior e, entre os da mesma versão,
    /// o de id mais curto, que é o nome-base, antes das variantes como `-mini` e das datas. No
    /// empate, vale a ordem da listagem.
    fn newest(self, models: &[Model]) -> Option<usize> {
        models
            .iter()
            .enumerate()
            .filter_map(|(index, model)| Some((self.version(&model.id)?, model.id.len(), index)))
            .min_by(|(version, length, _), (other, other_length, _)| {
                other.cmp(version).then(length.cmp(other_length))
            })
            .map(|(_, _, index)| index)
    }

    /// A versão do modelo, se ele é da família: os números separados por ponto logo depois do
    /// prefixo, como `5.6` em `gpt-5.6-sol`.
    fn version(self, id: &str) -> Option<Vec<u32>> {
        let rest = id.strip_prefix(self.prefix)?;
        let end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        let (number, after) = rest.split_at(end);
        let version = number
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<Vec<u32>>>()?;
        let tier = after
            .strip_prefix('-')
            .and_then(|after| after.split('-').next());
        self.tier
            .is_none_or(|wanted| tier == Some(wanted))
            .then_some(version)
    }
}

/// O modelo padrão de um provider (H51), com o modelo como o catálogo o descreve quando o padrão
/// saiu dele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultModel {
    pub spec: ModelSpec,
    /// O modelo como o turno o prepara, sem ler o catálogo de novo: o da listagem, ou o da
    /// tabela local quando o catálogo respondeu sem um modelo que converse; `None` quando o
    /// catálogo falhou.
    pub listed: Option<Model>,
}

impl DefaultModel {
    /// O padrão da tabela local, sem o catálogo.
    fn fixed(provider: &str, model: &str) -> Self {
        Self {
            spec: ModelSpec::new(provider, model),
            listed: None,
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
    callback_port: Option<u16>,
    github_url: Option<String>,
    github_api_url: Option<String>,
    api_url: Option<String>,
    /// The `OpenRouter`'s providers that can serve the requests (#228).
    allowed_providers: Option<Vec<String>>,
    /// How the `OpenRouter` orders them: `default` or `throughput` (#228).
    provider_order: Option<ProviderOrder>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    prompt_cache: Option<PromptCacheSection>,
}

/// The effective URL includes the default when a preset omits its `base_url`.
pub fn custom_endpoint(section: &Value) -> Option<&str> {
    section
        .get("base_url")
        .and_then(Value::as_str)
        .or_else(|| {
            section
                .get("preset")
                .and_then(Value::as_str)
                .and_then(preset_from_setting)
                .map(Preset::base_url)
        })
        .filter(|url| !url.is_empty())
}

fn instance_endpoint<'a>(id: &str, settings: &'a Settings) -> Option<&'a str> {
    let (_, _, values) = settings
        .files()
        .find(|(scope, _, _)| *scope == crate::SettingsScope::Instance)?;
    custom_endpoint(values.get(SECTION)?.get(id)?)
}

fn same_endpoint(left: &str, right: &str) -> bool {
    left.trim_end_matches('/') == right.trim_end_matches('/')
}

/// How the `OpenRouter` orders the providers that can serve a request (#228).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ProviderOrder {
    Default,
    Throughput,
}

/// O cache do prompt de um provider ou de um modelo nas settings.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PromptCacheSection {
    ttl: Option<Ttl>,
}

/// O TTL do cache do prompt nas settings: o nome de um [`CacheTtl`], ou `off`, que desliga.
#[derive(Debug, Clone, Copy)]
struct Ttl(Option<CacheTtl>);

/// O nome que desliga o cache do prompt.
const OFF: &str = "off";

impl<'de> Deserialize<'de> for Ttl {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        if name == OFF {
            return Ok(Self(None));
        }
        name.parse()
            .map(|ttl| Self(Some(ttl)))
            .map_err(serde::de::Error::custom)
    }
}

impl Ttl {
    const fn cache(self) -> Option<CacheTtl> {
        self.0
    }
}

/// O vendor dos modelos do provider embutido `id`, quando ele só serve os do próprio dono.
pub fn own_vendor(id: &str) -> Option<&'static str> {
    Builtin::from_id(id).and_then(Builtin::vendor)
}

/// The name the model selector shows for the provider `id`.
///
/// The reference's name of a built-in provider, as "`ChatGPT` Subscription" and "Grok" (#226),
/// and the id itself of a custom provider or a local model server.
pub fn source_name(id: &str) -> String {
    Builtin::from_id(id).map_or_else(|| id.to_owned(), |builtin| builtin.name().to_owned())
}

/// What the login of a built-in subscription provider reads from `providers.<id>`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoginSettings {
    pub issuer: Option<String>,
    pub callback_port: Option<u16>,
    pub github_url: Option<String>,
    pub github_api_url: Option<String>,
}

/// The login settings of the provider `id`.
pub fn login_settings(id: &str, settings: &Settings) -> Result<LoginSettings, SettingsError> {
    let section: Section = settings.get_at(&[SECTION, id])?.unwrap_or_default();
    Ok(LoginSettings {
        issuer: section.issuer,
        callback_port: section.callback_port,
        github_url: section.github_url,
        github_api_url: section.github_api_url,
    })
}

/// Endereços usados pelo login e pela descoberta do endpoint do Copilot.
pub fn copilot_github(env: &EnvLookup, web: Option<String>, api: Option<String>) -> GitHub {
    let dotcom = GitHub::dotcom();
    let web = nonempty_var(env, GITHUB_URL_VAR)
        .or(web)
        .unwrap_or_else(|| dotcom.web_url().to_owned());
    let api = nonempty_var(env, GITHUB_API_URL_VAR)
        .or(api)
        .unwrap_or_else(|| copilot_default_api(&web, &dotcom));
    GitHub::at(web, api)
}

fn copilot_default_api(web: &str, dotcom: &GitHub) -> String {
    if web.trim_end_matches('/') == dotcom.web_url() {
        return dotcom.api_url().to_owned();
    }
    if let Ok(address) = url::Url::parse(web)
        && address.scheme() == "https"
        && address.port().is_none()
        && address.path() == "/"
        && let Some(host) = address.host_str().filter(|host| host.ends_with(".ghe.com"))
    {
        return GitHub::enterprise(host).api_url().to_owned();
    }
    web.to_owned()
}

/// Se o provider `id` é um embutido de acesso por assinatura (J22).
pub fn is_subscription(id: &str) -> bool {
    Builtin::from_id(id).is_some_and(Builtin::is_subscription)
}

/// A seção das settings com as opções de cada modelo, por `provider/model-id`.
pub const MODELS_SECTION: &str = "models";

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

/// The value of `providers.<id>.preset` for the preset, as the settings name it.
pub const fn preset_setting(preset: Preset) -> &'static str {
    match preset {
        Preset::Ollama => "ollama",
        Preset::LmStudio => "lm_studio",
        Preset::LiteLlm => "litellm",
        Preset::DeepSeek => "deepseek",
        Preset::Mistral => "mistral",
        Preset::ZAi => "zai",
        Preset::XAi => "xai",
        Preset::Baseten => "baseten",
    }
}

/// The preset of a value of `providers.<id>.preset`.
pub fn preset_from_setting(value: &str) -> Option<Preset> {
    Preset::ALL
        .into_iter()
        .find(|preset| preset_setting(*preset) == value)
}

/// The id Settings › LLM Providers proposes for a custom provider made from the preset (#228):
/// the setting's name, with `-` in place of `_`, as the Trama's other ids.
pub fn preset_provider_id(preset: Preset) -> String {
    preset_setting(preset).replace('_', "-")
}

/// Whether `id` is a built-in provider's, which no custom provider can take.
pub fn is_builtin(id: &str) -> bool {
    Builtin::from_id(id).is_some()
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
    Builtin::from_id(id).is_some() || declared(id, settings)
}

/// Whether the settings declare a provider `id`.
fn declared(id: &str, settings: &Settings) -> bool {
    settings.keys(SECTION).iter().any(|name| name == id)
}

/// Whether a provider of the settings talks to `localhost` at `port`, by its address or its
/// preset's, as a declared Ollama.
fn declared_at(port: u16, settings: &Settings) -> bool {
    settings
        .keys(SECTION)
        .iter()
        .filter(|id| Builtin::from_id(id).is_none())
        .filter_map(|id| settings.get_at::<Section>(&[SECTION, id]).ok().flatten())
        .filter_map(|section| {
            section.base_url.or_else(|| {
                section
                    .preset
                    .map(|preset| preset.preset().base_url().to_owned())
            })
        })
        .filter_map(|url| reqwest::Url::parse(&url).ok())
        .any(|url| {
            matches!(url.scheme(), "http" | "https")
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                && url.port_or_known_default() == Some(port)
        })
}

/// Refuses a provider with a reserved agent id, including overrides supplied at runtime.
pub fn check_agent_id(id: &str, settings: &Settings) -> Result<(), crate::SettingsError> {
    if let Some(agent) = crate::known_agents::known(id)
        && settings
            .get_at::<serde_json::Value>(&[SECTION, id])?
            .is_some()
    {
        let key = format!("{SECTION}.{id}");
        return Err(crate::agents::known_conflict(&key, None, agent));
    }
    Ok(())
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
    /// The last conversing models each provider listed in this run (L142), which the selector
    /// shows at once while it asks the provider again.
    catalogs: Arc<Catalogs>,
    catalog_hash: RandomState,
    /// Whether it looks for the local model servers (#213).
    local_servers: bool,
    local_catalogs: Mutex<HashMap<&'static str, LocalCatalog>>,
    events: InstanceEvents,
}

type LocalModels = Arc<[Model]>;
type ProbeResult = Arc<tokio::sync::OnceCell<LocalProbe>>;

#[derive(Clone)]
enum LocalProbe {
    Responding(LocalModels),
    NoResponse,
}

impl LocalProbe {
    fn models(&self) -> Option<LocalModels> {
        match self {
            Self::Responding(models) if !models.is_empty() => Some(Arc::clone(models)),
            _ => None,
        }
    }
}

#[derive(Default)]
struct LocalCatalog {
    port: u16,
    latest: ProbeResult,
    previous: Option<LocalProbe>,
}

impl LocalCatalog {
    fn models(&self) -> Option<LocalModels> {
        self.observed().and_then(LocalProbe::models)
    }

    fn observed(&self) -> Option<&LocalProbe> {
        self.latest.get().or(self.previous.as_ref())
    }

    fn probe(&mut self, port: u16, refresh: bool) -> ProbeResult {
        if self.port != port {
            *self = Self {
                port,
                ..Self::default()
            };
        } else if self
            .latest
            .get()
            .is_some_and(|result| refresh || result.models().is_none())
        {
            self.previous = self.observed().cloned();
            self.latest = Arc::default();
        }
        Arc::clone(&self.latest)
    }
}

type Catalogs = Mutex<HashMap<String, Catalog>>;

struct Catalog {
    fingerprint: u64,
    models: Option<Vec<Model>>,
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
    pub fn new(
        instance: &Instance,
        env: EnvLookup,
        keys: SharedKeys,
        home: Option<&Path>,
        events: InstanceEvents,
    ) -> Self {
        Self {
            credentials: Arc::new(credentials::for_instance(instance, &env, keys, home)),
            env,
            catalogs: Arc::default(),
            catalog_hash: RandomState::new(),
            local_servers: true,
            local_catalogs: Mutex::default(),
            events,
        }
    }

    /// The environment the providers read their credentials from, before the stored ones.
    pub fn env(&self) -> EnvLookup {
        self.env.clone()
    }

    /// Whether the providers look for the local model servers (#213).
    #[must_use]
    pub const fn with_local_servers(mut self, on: bool) -> Self {
        self.local_servers = on;
        self
    }

    /// Looks for the local model servers, Ollama and LM Studio, at their ports, each within the
    /// probe's deadline (#213, L145), and keeps the ones their own API confirms, with the models
    /// they list. A server that is gone or no longer confirmed leaves the list.
    pub async fn probe_local_servers(&self, settings: &Settings) {
        let [first, second] = &local_servers::SERVERS;
        tokio::join!(
            self.probe(first.id, settings, true),
            self.probe(second.id, settings, true)
        );
    }

    /// Whether `id` is a local model server that works as a provider now: one the person did not
    /// declare, which the last probe confirmed or, without one, a probe confirms now, as for
    /// `trama run -m ollama/<model>`.
    pub async fn confirm_local(&self, id: &str, settings: &Settings) -> bool {
        self.local_catalog(id, settings).is_some() || self.probe(id, settings, false).await
    }

    async fn probe(&self, id: &str, settings: &Settings, refresh: bool) -> bool {
        let Some((server, port)) = self.local_endpoint(id, settings) else {
            return false;
        };
        let result = self
            .local_catalogs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(server.id)
            .or_default()
            .probe(port, refresh);
        let observed = result
            .get_or_init(|| async {
                match server.probe(port, settings, self.credentials()).await {
                    Some(models) => LocalProbe::Responding(models),
                    None => LocalProbe::NoResponse,
                }
            })
            .await;
        self.events.send(InstanceEvent::LocalModelServersChanged);
        observed.models().is_some()
    }

    fn local_endpoint(&self, id: &str, settings: &Settings) -> Option<(&'static LocalServer, u16)> {
        let server = local_servers::server(id)?;
        let port = server.port(settings);
        (self.local_servers
            && !declared(id, settings)
            && !declared_at(port, settings)
            && !matches!(crate::agents::declared(settings, id), Ok(Some(_))))
        .then_some((server, port))
    }

    fn local_catalog(
        &self,
        id: &str,
        settings: &Settings,
    ) -> Option<(&'static LocalServer, u16, LocalModels)> {
        let (server, port) = self.local_endpoint(id, settings)?;
        let models = self
            .local_catalogs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(server.id)
            .filter(|catalog| catalog.port == port)
            .and_then(LocalCatalog::models)?;
        Some((server, port, models))
    }

    pub fn local_server_states(&self, settings: &Settings) -> [LocalServerState; 2] {
        let catalogs = self
            .local_catalogs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        local_servers::SERVERS.each_ref().map(|server| {
            let status = match self.local_endpoint(server.id, settings) {
                None => LocalServerStatus::DiscoverySkipped,
                Some((_, port)) => match catalogs
                    .get(server.id)
                    .filter(|catalog| catalog.port == port)
                    .and_then(LocalCatalog::observed)
                {
                    Some(LocalProbe::Responding(_)) => LocalServerStatus::Responding,
                    Some(LocalProbe::NoResponse) => LocalServerStatus::NoResponse,
                    None => LocalServerStatus::NotProbed,
                },
            };
            LocalServerState {
                id: server.id,
                name: server.preset.name(),
                status,
            }
        })
    }

    /// O modelo padrão do primeiro provider da M3a com credencial (H17), pelo catálogo dele
    /// (H51); sem nenhum provider com credencial, o da Anthropic, cujo turno termina pedindo a
    /// chave.
    pub async fn default_model(&self, settings: &Settings) -> Result<DefaultModel, RuntimeError> {
        match self.first_with_credential(|_| true).await {
            Some(builtin) => self.catalog_default(builtin, settings).await,
            None => Ok(DefaultModel::fixed(DEFAULT_PROVIDER, DEFAULT_MODEL)),
        }
    }

    /// The default model of the built-in provider `id`, from its catalog (H51), once it has a
    /// credential, as the onboarding takes it after the person signs in (#214). Another id, or a
    /// provider without a credential, gives none.
    pub async fn provider_default(
        &self,
        id: &str,
        settings: &Settings,
    ) -> Result<Option<ModelSpec>, RuntimeError> {
        let Some(builtin) = Builtin::from_id(id) else {
            return Ok(None);
        };
        let credentials = Arc::clone(&self.credentials);
        let signed_in = tokio::task::spawn_blocking(move || {
            matches!(builtin.resolve(&credentials), Ok(Some(_)))
        })
        .await
        .unwrap_or(false);
        if !signed_in {
            return Ok(None);
        }
        Ok(Some(self.catalog_default(builtin, settings).await?.spec))
    }

    /// O modelo padrão do primeiro provider da M3a com credencial que aceita pedido auxiliar
    /// (H19), pelo catálogo dele (H51), se há um.
    pub async fn auxiliary_default(
        &self,
        settings: &Settings,
    ) -> Result<Option<DefaultModel>, RuntimeError> {
        match self.first_with_credential(Builtin::accepts_auxiliary).await {
            Some(builtin) => self.catalog_default(builtin, settings).await.map(Some),
            None => Ok(None),
        }
    }

    /// O padrão que o catálogo do provider dá (H51), ou o da tabela local quando o catálogo falha
    /// ou não tem modelo que converse. Num catálogo vazio, o modelo da tabela já vem pronto para o
    /// turno, que não lê o catálogo de novo para recusá-lo. Uma seção do provider nas settings que
    /// não monta o provider é recusada.
    async fn catalog_default(
        &self,
        builtin: Builtin,
        settings: &Settings,
    ) -> Result<DefaultModel, RuntimeError> {
        let provider = self.build(builtin.id(), settings)?;
        let models = match provider.models().await {
            Ok(models) => Some(models),
            Err(failure) => {
                tracing::debug!(
                    provider = builtin.id(),
                    category = ?failure.category,
                    "the catalog gave no default model"
                );
                None
            }
        };
        Ok(match models {
            Some(models) => {
                let model = builtin
                    .pick(models)
                    .unwrap_or_else(|| Model::new(builtin.fallback_model()));
                DefaultModel {
                    spec: ModelSpec::new(builtin.id(), &model.id),
                    listed: Some(model),
                }
            }
            None => DefaultModel::fixed(builtin.id(), builtin.fallback_model()),
        })
    }

    /// O primeiro provider da M3a, na ordem do modelo padrão, que `accepted` aceita e tem
    /// credencial.
    async fn first_with_credential(&self, accepted: fn(Builtin) -> bool) -> Option<Builtin> {
        let credentials = Arc::clone(&self.credentials);
        tokio::task::spawn_blocking(move || {
            Builtin::ALL
                .into_iter()
                .filter(|builtin| accepted(*builtin))
                .find(|builtin| matches!(builtin.resolve(&credentials), Ok(Some(_))))
        })
        .await
        .ok()
        .flatten()
    }

    /// The providers whose models the model selector lists (#151): the built-in ones with a
    /// credential, in the order of the default model, the custom ones of the settings, and the
    /// local model servers the probe confirmed (#213), unless a declared provider already points
    /// at the same port.
    pub async fn listed(&self, settings: &Settings) -> Vec<String> {
        let mut ids = self.configured(settings).await;
        ids.extend(
            local_servers::SERVERS
                .iter()
                .filter(|server| self.local_catalog(server.id, settings).is_some())
                .map(|server| server.id.to_owned()),
        );
        ids
    }

    async fn configured(&self, settings: &Settings) -> Vec<String> {
        let credentials = Arc::clone(&self.credentials);
        let mut ids: Vec<String> = tokio::task::spawn_blocking(move || {
            Builtin::ALL
                .into_iter()
                .filter(|builtin| matches!(builtin.resolve(&credentials), Ok(Some(_))))
                .map(|builtin| builtin.id().to_owned())
                .collect()
        })
        .await
        .unwrap_or_default();
        ids.extend(
            settings
                .keys(SECTION)
                .into_iter()
                .filter(|id| Builtin::from_id(id).is_none() && exists(id, settings)),
        );
        ids
    }

    /// The models of the provider's catalog that converse, for the model selector (#151). The
    /// last listing of this run comes at once, and the provider is asked again in the background
    /// for the next time (L142); without one, the provider is asked now.
    pub async fn chat_models(&self, id: &str, settings: &Settings) -> Result<Vec<Model>, String> {
        if let Some((_, _, models)) = self.local_catalog(id, settings) {
            return Ok(models.to_vec());
        }
        let provider = self
            .build(id, settings)
            .map_err(|error| error.to_string())?;
        let fingerprint = self.catalog_fingerprint(id, settings).await;
        let cached = self.select_catalog(id, fingerprint);
        match cached {
            Some(models) => {
                let catalogs = Arc::clone(&self.catalogs);
                let id = id.to_owned();
                tokio::spawn(
                    async move { list(&catalogs, &id, fingerprint, provider.as_ref()).await },
                );
                Ok(models)
            }
            None => list(&self.catalogs, id, fingerprint, provider.as_ref()).await,
        }
    }

    /// Asks each provider with a credential for its catalog, so the selector's first opening
    /// shows it at once (L142). A provider that fails is asked again when the selector opens.
    pub async fn load_catalogs(&self, settings: &Settings) {
        for id in self.configured(settings).await {
            if let Ok(provider) = self.build(&id, settings) {
                let fingerprint = self.catalog_fingerprint(&id, settings).await;
                self.select_catalog(&id, fingerprint);
                if list(&self.catalogs, &id, fingerprint, provider.as_ref())
                    .await
                    .is_err()
                {
                    tracing::warn!(provider = id, "the provider's catalog did not load");
                }
            }
        }
    }

    /// The effective connection settings and credential, hashed with a process-local key.
    async fn catalog_fingerprint(&self, id: &str, settings: &Settings) -> Option<u64> {
        let config = settings.get_at::<Value>(&[SECTION, id]).ok()?;
        let builtin = Builtin::from_id(id);
        let preset = settings
            .get_at::<PresetName>(&[SECTION, id, "preset"])
            .ok()?;
        let legacy_endpoint = instance_endpoint(id, settings).map(str::to_owned);
        let id = id.to_owned();
        let credentials = self.credentials();
        let env = Arc::clone(&self.env);
        let hash = self.catalog_hash.clone();
        tokio::task::spawn_blocking(move || {
            let resolved = if let Some(builtin) = builtin {
                builtin.resolve(&credentials)
            } else {
                let endpoint = custom_endpoint(config.as_ref()?)?;
                let variables: &[_] = preset
                    .map(PresetName::preset)
                    .or_else(|| Preset::from_url(endpoint))
                    .map_or(&[], Preset::variables);
                let allow_legacy = legacy_endpoint
                    .as_deref()
                    .is_none_or(|legacy| same_endpoint(endpoint, legacy));
                credentials.resolve_custom(&id, endpoint, variables, allow_legacy)
            }
            .ok()?;
            let credential = resolved.map(|resolved| resolved.credential);
            let anthropic_url = (builtin == Some(Builtin::Anthropic))
                .then(|| env(ANTHROPIC_BASE_URL))
                .flatten();
            let bytes = serde_json::to_vec(&(config, credential, anthropic_url)).ok()?;
            Some(hash.hash_one(bytes))
        })
        .await
        .ok()
        .flatten()
    }

    fn select_catalog(&self, id: &str, fingerprint: Option<u64>) -> Option<Vec<Model>> {
        let mut catalogs = self.catalogs.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(fingerprint) = fingerprint else {
            catalogs.remove(id);
            return None;
        };
        let catalog = catalogs.entry(id.to_owned()).or_insert(Catalog {
            fingerprint,
            models: None,
        });
        if catalog.fingerprint != fingerprint {
            *catalog = Catalog {
                fingerprint,
                models: None,
            };
        }
        let models = catalog.models.clone();
        drop(catalogs);
        models
    }

    /// O provider com este id, pronto para o turno.
    pub fn build(&self, id: &str, settings: &Settings) -> Result<Arc<dyn Provider>, RuntimeError> {
        self.build_with_local_catalog(id, settings)
            .map(|(provider, _)| provider)
    }

    /// Builds a provider with the native catalog of a confirmed local endpoint, if available.
    pub(crate) fn build_with_local_catalog(
        &self,
        id: &str,
        settings: &Settings,
    ) -> Result<(Arc<dyn Provider>, Option<LocalModels>), RuntimeError> {
        check_agent_id(id, settings)?;
        let key = format!("{SECTION}.{id}");
        let builtin = Builtin::from_id(id);
        if let Some((server, port, models)) = self.local_catalog(id, settings) {
            let mut provider = CustomProvider::from_local_preset(id, server.preset, port);
            if server.preset == Preset::LmStudio {
                provider = provider.with_credentials(self.credentials());
            }
            return Ok((Arc::new(provider), Some(models)));
        }
        if !exists(id, settings) {
            return Err(RuntimeError::UnknownProvider {
                provider: id.to_owned(),
            });
        }
        let section: Section = settings
            .get_at(&[SECTION, id])
            .map_err(RuntimeError::from)?
            .unwrap_or_default();
        let provider = match builtin {
            Some(builtin) => self.builtin(builtin, section),
            None => self.custom(id, &key, section, instance_endpoint(id, settings))?,
        };
        Ok((provider, None))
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
                let sort = (section.provider_order == Some(ProviderOrder::Throughput))
                    .then(|| "throughput".to_owned());
                let openrouter = OpenRouter::from_credentials(self.credentials())
                    .with_routing(section.allowed_providers.unwrap_or_default(), sort);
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

    /// O que lê os valores das credenciais de provider, cada um com o nome do marcador: as
    /// variáveis de credencial do ambiente com o nome delas, e os segredos guardados pelo
    /// `trama auth login` com a variável do provider ou, sem ela, o nome dele. A leitura abre o
    /// arquivo cifrado, que pode esperar o keychain: roda fora do runtime.
    pub fn credential_values(&self) -> impl FnOnce() -> Vec<(String, String)> + Send + 'static {
        let credentials = Arc::clone(&self.credentials);
        let env = self.env.clone();
        move || stored_and_environment(&credentials, &env)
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
            nonempty_var(&self.env, CHATGPT_ISSUER_VAR).or(section.issuer),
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
            nonempty_var(&self.env, GROK_ISSUER_VAR).or(section.issuer),
            GrokLogin::with_issuer,
        );
        let grok = with(login.provider(), section.base_url, |grok, url| {
            grok.with_base_url(url)
        });
        Arc::new(with(grok, section.api_url, |grok, url| {
            grok.with_api_url(url)
        }))
    }

    fn copilot(&self, section: Section) -> Arc<dyn Provider> {
        let github = copilot_github(&self.env, section.github_url, section.github_api_url);
        let login = Login::new(self.credentials()).with_github(github);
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
        legacy_endpoint: Option<&str>,
    ) -> Result<Arc<dyn Provider>, RuntimeError> {
        let endpoint = section
            .base_url
            .as_deref()
            .or_else(|| section.preset.map(|preset| preset.preset().base_url()));
        let allow_legacy = legacy_endpoint
            .is_none_or(|legacy| endpoint.is_some_and(|url| same_endpoint(url, legacy)));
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
        let mut custom = custom.with_scoped_credentials(self.credentials(), allow_legacy);
        for (name, value) in &section.headers {
            custom = custom
                .with_header(name, value)
                .map_err(|error| SettingsError::invalid(key, None, error.to_string()))?;
        }
        Ok(Arc::new(custom))
    }
}

/// O cache do prompt dos requests de conversa do `model` no provider `id` (J13, J14, J34), pelas
/// settings: o TTL de `models.<id>.prompt_cache`, senão o de `providers.<id>.prompt_cache`, senão o
/// padrão do provider.
///
/// Na Messages API, a Anthropic e os modelos Claude do `OpenCode` têm `1h` por padrão, e o Copilot
/// e os custom em `messages` vêm desligados; num custom, o `5m` vai como marcador explícito na
/// última mensagem. Na Responses, a `OpenAI`, o `ChatGPT` e os modelos GPT do `OpenCode` têm `1h`, e
/// o Grok vem desligado. O `OpenRouter` tem `1h`. O Copilot fora da Messages, o Gemini e os outros
/// custom ficam sem cache, com a setting ignorada.
pub fn prompt_cache(
    id: &str,
    model: &Model,
    settings: &Settings,
) -> Result<Option<PromptCache>, RuntimeError> {
    let section: Section = settings.get_at(&[SECTION, id])?.unwrap_or_default();
    let messages = model.api == Some(Api::Messages);
    let (default, custom) = match Builtin::from_id(id) {
        Some(Builtin::Anthropic | Builtin::OpenAi | Builtin::ChatGpt | Builtin::OpenRouter) => {
            (Some(CacheTtl::OneHour), false)
        }
        Some(Builtin::OpenCodeGo | Builtin::OpenCodeZen)
            if matches!(model.api, Some(Api::Messages | Api::Responses)) =>
        {
            (Some(CacheTtl::OneHour), false)
        }
        Some(Builtin::Grok) => (None, false),
        Some(Builtin::Copilot) if messages => (None, false),
        None if section.preset.is_none() && matches!(section.api, Some(ApiName::Messages)) => {
            (None, true)
        }
        _ => return Ok(None),
    };
    let key = format!("{id}/{}", model.id);
    let of_model: Option<PromptCacheSection> =
        settings.get_at(&[MODELS_SECTION, &key, "prompt_cache"])?;
    let ttl = of_model
        .and_then(|cache| cache.ttl)
        .or_else(|| section.prompt_cache.and_then(|cache| cache.ttl))
        .map_or(default, Ttl::cache);
    Ok(ttl.map(|ttl| PromptCache {
        ttl,
        mode: if custom && ttl == CacheTtl::FiveMinutes {
            CacheMode::Explicit
        } else {
            CacheMode::Top
        },
    }))
}

/// Se o request com o `cache` do `model` no provider `id` leva um marcador explícito de cache: a
/// família Messages e o `OpenRouter` com o cache ligado (J36). A `prompt_cache_key` da Responses
/// não é marcador.
pub fn explicit_cache_marker(id: &str, model: &Model, cache: Option<PromptCache>) -> bool {
    let responses = match Builtin::from_id(id) {
        Some(Builtin::OpenAi | Builtin::ChatGpt | Builtin::Grok) => true,
        Some(Builtin::OpenCodeGo | Builtin::OpenCodeZen) => model.api == Some(Api::Responses),
        _ => false,
    };
    cache.is_some() && !responses
}

const fn custom_api(api: ApiName) -> CustomApi {
    match api {
        ApiName::ChatCompletions => CustomApi::ChatCompletions,
        ApiName::Responses => CustomApi::Responses,
        ApiName::Messages => CustomApi::Messages,
    }
}

/// As variáveis de credencial do ambiente e os segredos guardados, com o nome do marcador.
fn stored_and_environment(credentials: &Credentials, env: &EnvLookup) -> Vec<(String, String)> {
    let mut values: Vec<(String, String)> = credential_env_vars()
        .filter_map(|variable| {
            let value = env(variable)?;
            Some((variable.to_owned(), value.trim().to_owned()))
        })
        .collect();
    match credentials.stored_secrets() {
        Ok(stored) => {
            for (provider, secrets) in stored {
                let name = provider
                    .env_vars()
                    .first()
                    .map_or_else(|| provider.name().into_owned(), |var| (*var).to_owned());
                values.extend(
                    secrets
                        .into_iter()
                        .map(|secret| (name.clone(), secret.trim().to_owned())),
                );
            }
        }
        Err(error) => {
            tracing::warn!(%error, "the stored provider credentials could not be read for redaction");
        }
    }
    values
}

/// `provider` com o valor aplicado por `apply`, quando há um.
fn with<P>(provider: P, value: Option<String>, apply: impl FnOnce(P, String) -> P) -> P {
    match value {
        Some(value) => apply(provider, value),
        None => provider,
    }
}

#[cfg(test)]
#[path = "providers_tests.rs"]
mod tests;

/// The conversing models of the provider's catalog, kept as its last listing when it answers.
async fn list(
    catalogs: &Catalogs,
    id: &str,
    fingerprint: Option<u64>,
    provider: &dyn Provider,
) -> Result<Vec<Model>, String> {
    let models: Vec<Model> = provider
        .models()
        .await
        .map_err(|failure| {
            // A catalog response may echo request credentials in its error body.
            let category = failure.category.as_str().replace('_', " ");
            failure.status.map_or_else(
                || format!("Model catalog request failed ({category})."),
                |status| format!("Model catalog request failed (HTTP {status}, {category})."),
            )
        })?
        .into_iter()
        .filter(|model| chats(&model.id))
        .collect();
    let mut catalogs = catalogs.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(catalog) = catalogs.get_mut(id)
        && Some(catalog.fingerprint) == fingerprint
    {
        catalog.models = Some(models.clone());
    }
    drop(catalogs);
    Ok(models)
}
