//! As credenciais da pessoa: chaves de API e tokens dos logins por assinatura (F19).
//!
//! Ficam num arquivo só, `credentials.enc`, na pasta de configuração do usuário (`~/.trama/`),
//! cifrado com uma chave que fica fora dele, no keychain ([`KeySource`]). Nada sincroniza.
//!
//! Na hora de usar, [`Credentials::resolve`] procura nesta ordem: a variável de ambiente do
//! provider, a credencial guardada e, no `OpenCode`, a chave que o CLI dele guardou no `auth.json`.
//!
//! O cofre de segredos com nome ([`Vault`]) fica no mesmo esquema, num arquivo irmão,
//! `secrets.enc`, cifrado com a mesma chave (I54), e as credenciais dos ambientes remotos
//! ([`EnvironmentCredentials`]), em `environments.enc` (R08).

mod environments;
mod file;
mod key;
mod opencode;
mod store;
mod vault;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use trama_core::{FailureCategory, Timestamp};

use crate::Failure;

pub use environments::{EnvironmentCredentials, EnvironmentSecret};
pub use key::{CipherKey, KeyError, KeySource, Keychain};
use store::Store;
pub use vault::{StoredSecret, Vault};

/// O que um arquivo cifrado da pasta do Trama guarda.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptedFile {
    /// As credenciais dos providers, em `credentials.enc`.
    Credentials,
    /// O cofre de segredos com nome, em `secrets.enc`.
    Secrets,
    /// As senhas e as chaves próprias dos ambientes remotos, em `environments.enc`.
    Environments,
}

impl EncryptedFile {
    /// O nome do arquivo cifrado dentro da pasta.
    const fn file_name(self) -> &'static str {
        match self {
            Self::Credentials => "credentials.enc",
            Self::Secrets => "secrets.enc",
            Self::Environments => "environments.enc",
        }
    }

    /// O arquivo ao lado do cifrado que os processos do Trama travam para gravar um por vez.
    const fn lock_name(self) -> &'static str {
        match self {
            Self::Credentials => "credentials.lock",
            Self::Secrets => "secrets.lock",
            Self::Environments => "environments.lock",
        }
    }

    /// O dado associado da cifra, que amarra o texto cifrado ao que o arquivo guarda.
    const fn associated_data(self) -> &'static [u8] {
        match self {
            Self::Credentials => b"trama/credentials/v1",
            Self::Secrets => b"trama/secrets/v1",
            Self::Environments => b"trama/environments/v1",
        }
    }

    /// O arquivo, nas mensagens: "o arquivo de credenciais".
    const fn named(self) -> &'static str {
        match self {
            Self::Credentials => "de credenciais",
            Self::Secrets => "do cofre de segredos",
            Self::Environments => "das credenciais dos ambientes",
        }
    }

    /// O que ele guarda, nas mensagens: "as credenciais".
    const fn held(self) -> &'static str {
        match self {
            Self::Credentials => "as credenciais",
            Self::Secrets => "os segredos",
            Self::Environments => "as credenciais dos ambientes",
        }
    }
}

/// A pasta de configuração do usuário do Trama, `~/.trama/` (D23), ou `None` sem home.
pub fn user_dir() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".trama"))
}

/// Onde o CLI do `OpenCode` guarda o `auth.json` dele, na ordem em que a chave é procurada. Vazio
/// sem home.
pub fn opencode_cli_auth_files() -> Vec<PathBuf> {
    std::env::home_dir()
        .map(|home| opencode_cli_auth_files_in(&home))
        .unwrap_or_default()
}

/// Como [`opencode_cli_auth_files`], a partir da pasta home dada.
pub fn opencode_cli_auth_files_in(home: &Path) -> Vec<PathBuf> {
    opencode::default_files(home)
}

/// O provider dono de uma credencial.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProviderId {
    Anthropic,
    OpenAi,
    /// O Google Gemini.
    Google,
    OpenRouter,
    /// O `OpenCode` Zen.
    OpenCodeZen,
    /// O `OpenCode` Go, a assinatura do `OpenCode`.
    OpenCodeGo,
    /// O login por assinatura do `ChatGPT`.
    ChatGpt,
    /// O login por assinatura do Grok.
    Grok,
    /// The xAI API key, which the Grok source uses without a login on the subscription (L181).
    XAi,
    /// O GitHub Copilot.
    Copilot,
    /// A `TypeSafe`, dona do Jev, que pode compactar a thread no lugar do método da referência.
    TypeSafe,
    /// Um provider custom, pelo id que a pessoa deu a ele.
    Custom(String),
}

impl ProviderId {
    /// O nome do provider, com que a credencial fica guardada e com que ele aparece nos comandos e
    /// no registro de uso. O prefixo dos custom evita que um deles com o nome de um provider
    /// conhecido pegue a credencial dele.
    pub fn name(&self) -> Cow<'_, str> {
        let name = match self {
            Self::Anthropic => "anthropic",
            Self::OpenAi => "openai",
            Self::Google => "google",
            Self::OpenRouter => "openrouter",
            Self::OpenCodeZen => "opencode",
            Self::OpenCodeGo => "opencode-go",
            Self::ChatGpt => "chatgpt",
            Self::Grok => "grok",
            Self::XAi => "xai",
            Self::Copilot => "copilot",
            Self::TypeSafe => "typesafe",
            Self::Custom(id) => return Cow::Owned(format!("custom:{id}")),
        };
        Cow::Borrowed(name)
    }

    /// As variáveis de ambiente que passam na frente da credencial guardada, na ordem em que são
    /// lidas.
    pub const fn env_vars(&self) -> &'static [&'static str] {
        match self {
            Self::Anthropic => &["ANTHROPIC_API_KEY"],
            Self::OpenAi => &["OPENAI_API_KEY"],
            Self::Google => &["GEMINI_API_KEY"],
            Self::OpenRouter => &["OPENROUTER_API_KEY"],
            Self::OpenCodeGo => &["OPENCODE_GO_API_KEY"],
            Self::Copilot => &["GH_COPILOT_TOKEN", "GITHUB_COPILOT_TOKEN"],
            Self::XAi => &["XAI_API_KEY"],
            Self::TypeSafe => &["TYPESAFE_API_KEY"],
            // A variável de um custom vem do preset dele, não do id.
            Self::OpenCodeZen | Self::ChatGpt | Self::Grok | Self::Custom(_) => &[],
        }
    }
}

/// Os providers que não são custom.
const BUILTIN: [ProviderId; 11] = [
    ProviderId::Anthropic,
    ProviderId::OpenAi,
    ProviderId::Google,
    ProviderId::OpenRouter,
    ProviderId::OpenCodeZen,
    ProviderId::OpenCodeGo,
    ProviderId::ChatGpt,
    ProviderId::Grok,
    ProviderId::XAi,
    ProviderId::Copilot,
    ProviderId::TypeSafe,
];

impl ProviderId {
    /// O provider pelo nome com que a credencial fica guardada, o de [`ProviderId::name`].
    fn from_name(name: &str) -> Option<Self> {
        if let Some(id) = name.strip_prefix("custom:").filter(|id| !id.is_empty()) {
            return Some(Self::Custom(id.to_owned()));
        }
        BUILTIN.into_iter().find(|provider| provider.name() == name)
    }
}

/// As variáveis de ambiente que guardam credenciais de provider.
///
/// As de cada provider e a chave de cada preset de serviço compatível. Um processo que o Trama
/// sobe para o modelo, como o terminal, não herda nenhuma delas.
pub fn credential_env_vars() -> impl Iterator<Item = &'static str> {
    BUILTIN
        .into_iter()
        .flat_map(|provider| provider.env_vars().iter().copied())
        .chain(
            crate::custom::Preset::ALL
                .iter()
                .map(|preset| preset.env_var())
                // The xAI preset's variable is also the Grok source's (L181): listed once.
                .filter(|variable| {
                    !BUILTIN
                        .iter()
                        .any(|provider| provider.env_vars().contains(variable))
                }),
        )
}

impl fmt::Display for ProviderId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Anthropic => "Anthropic",
            Self::OpenAi => "OpenAI",
            Self::Google => "Google Gemini",
            Self::OpenRouter => "OpenRouter",
            Self::OpenCodeZen => "OpenCode Zen",
            Self::OpenCodeGo => "OpenCode Go",
            Self::ChatGpt => "ChatGPT",
            Self::Grok => "Grok",
            Self::XAi => "xAI",
            Self::Copilot => "GitHub Copilot",
            Self::TypeSafe => "TypeSafe",
            Self::Custom(id) => id,
        };
        f.write_str(name)
    }
}

/// Uma credencial resolvida e de onde ela veio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub credential: Credential,
    pub source: Source,
}

/// De onde veio uma credencial resolvida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Da variável de ambiente com este nome.
    Environment(&'static str),
    /// Do arquivo cifrado.
    Stored,
    /// Do `auth.json` do CLI do `OpenCode`, neste caminho.
    OpenCodeCli(PathBuf),
}

/// Uma credencial guardada.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Credential {
    /// Uma chave de API, ou um token pronto para mandar, como o de `GH_COPILOT_TOKEN`.
    ApiKey { key: String },
    /// Os tokens de um login por assinatura.
    #[serde(rename = "oauth")]
    OAuth(OAuthTokens),
}

impl Credential {
    /// Uma chave de API.
    pub fn api_key(key: impl Into<String>) -> Self {
        Self::ApiKey { key: key.into() }
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ApiKey { .. } => f.write_str("ApiKey(..)"),
            Self::OAuth(tokens) => f.debug_tuple("OAuth").field(tokens).finish(),
        }
    }
}

/// Os tokens de um login por assinatura (`ChatGPT`, Grok, Copilot).
///
/// O refresh token é obrigatório (F18); o access token fica com a expiração que o emissor deu,
/// para quem renova saber quando trocar.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OAuthTokens {
    pub refresh_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    /// Quando o access token expira.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "millis")]
    pub expires_at: Option<Timestamp>,
    /// A conta no emissor, como o `account_id` do `ChatGPT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// O endereço do emissor onde a pessoa entrou e onde o token é renovado, como o de um GitHub
    /// Enterprise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer_url: Option<String>,
    /// O endereço da API que o login descobriu, como o endpoint do Copilot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,
}

impl OAuthTokens {
    /// Os tokens só com o refresh token.
    pub fn new(refresh_token: impl Into<String>) -> Self {
        Self {
            refresh_token: refresh_token.into(),
            access_token: None,
            expires_at: None,
            account_id: None,
            issuer_url: None,
            api_url: None,
        }
    }

    /// Com o access token e quando ele expira.
    #[must_use]
    pub fn with_access(mut self, token: impl Into<String>, expires_at: Option<Timestamp>) -> Self {
        self.access_token = Some(token.into());
        self.expires_at = expires_at;
        self
    }

    /// Com a conta no emissor.
    #[must_use]
    pub fn with_account(mut self, account_id: impl Into<String>) -> Self {
        self.account_id = Some(account_id.into());
        self
    }

    /// Com o endereço do emissor onde a pessoa entrou.
    #[must_use]
    pub fn with_issuer(mut self, issuer_url: impl Into<String>) -> Self {
        self.issuer_url = Some(issuer_url.into());
        self
    }

    /// Com o endereço da API que o login descobriu.
    #[must_use]
    pub fn with_api(mut self, api_url: impl Into<String>) -> Self {
        self.api_url = Some(api_url.into());
        self
    }
}

impl fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os tokens ficam fora do Debug para não vazar em log.
        f.debug_struct("OAuthTokens")
            .field("expires_at", &self.expires_at)
            .field("account_id", &self.account_id)
            .field("issuer_url", &self.issuer_url)
            .field("api_url", &self.api_url)
            .finish_non_exhaustive()
    }
}

/// Instantes guardados como milissegundos desde a época Unix.
mod millis {
    use serde::{Deserialize, Deserializer, Serializer};
    use trama_core::Timestamp;

    #[allow(
        clippy::ref_option,
        reason = "Assinatura exigida por serde(with) para o campo Option."
    )]
    pub(super) fn serialize<S: Serializer>(
        instant: &Option<Timestamp>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match instant {
            Some(instant) => serializer.serialize_i64(instant.as_millis()),
            None => serializer.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Timestamp>, D::Error> {
        Ok(Option::<i64>::deserialize(deserializer)?.map(Timestamp::from_millis))
    }
}

/// Por que as credenciais não puderam ser lidas ou gravadas.
#[derive(Debug, thiserror::Error)]
pub enum CredentialError {
    /// O sistema não diz qual é a pasta home, onde fica a pasta do Trama.
    #[error("não foi possível achar a pasta home para guardar as credenciais do Trama")]
    NoHome,
    /// O arquivo não pôde ser lido ou gravado.
    #[error("não foi possível acessar o arquivo {} {}: {source}", contents.named(), path.display())]
    Io {
        contents: EncryptedFile,
        path: PathBuf,
        source: io::Error,
    },
    /// O arquivo não tem o formato do que ele guarda.
    #[error("o arquivo {} {} está corrompido", contents.named(), path.display())]
    Corrupted {
        contents: EncryptedFile,
        path: PathBuf,
    },
    /// O arquivo foi gravado num formato mais novo que esta versão do Trama.
    #[error("o arquivo {} {} foi gravado por uma versão mais nova do Trama (formato {version}); o arquivo foi mantido", contents.named(), path.display())]
    UnsupportedVersion {
        contents: EncryptedFile,
        path: PathBuf,
        version: u8,
    },
    /// O arquivo existe, mas a chave de cifra não está no keychain.
    #[error("a chave de cifra das credenciais não está no keychain; o arquivo {} foi mantido", path.display())]
    MissingKey { path: PathBuf },
    /// O arquivo não decifra com a chave do keychain.
    #[error("{} de {} não decifram com a chave do keychain; o arquivo foi mantido", contents.held(), path.display())]
    Undecryptable {
        contents: EncryptedFile,
        path: PathBuf,
    },
    /// O keychain não leu ou não guardou a chave de cifra.
    #[error("o keychain recusou a chave de cifra das credenciais: {0}")]
    Keychain(#[from] KeyError),
    #[error("nenhuma chave de API para este endereço de {provider}")]
    MissingCustomKey { provider: ProviderId },
}

/// O que o arquivo guarda.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Document {
    credentials: BTreeMap<String, Credential>,
    /// Even without a key, a rotated endpoint must never fall back to another key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    custom_endpoints: BTreeMap<String, String>,
}

/// Lê uma variável de ambiente.
type EnvLookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// As credenciais guardadas numa pasta, resolvidas com as variáveis de ambiente.
pub struct Credentials {
    store: Store,
    env: EnvLookup,
    opencode_auth: Vec<PathBuf>,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("store", &self.store)
            .field("opencode_auth", &self.opencode_auth)
            .finish_non_exhaustive()
    }
}

impl Credentials {
    /// As credenciais guardadas em `dir`, cifradas com a chave de `keys`, sem variáveis de
    /// ambiente nem `auth.json` do `OpenCode`.
    pub fn new(dir: impl AsRef<Path>, keys: impl KeySource + 'static) -> Self {
        Self {
            store: Store::new(dir.as_ref(), EncryptedFile::Credentials, Box::new(keys)),
            env: Box::new(|_| None),
            opencode_auth: Vec::new(),
        }
    }

    /// As credenciais da pessoa: o arquivo em [`user_dir`], a chave no [`Keychain`] do Trama, as
    /// variáveis de ambiente do processo e o `auth.json` do CLI do `OpenCode`.
    ///
    /// Nada é lido aqui: o arquivo e o keychain só são abertos quando uma credencial é pedida.
    pub fn for_user() -> Result<Self, CredentialError> {
        let dir = user_dir().ok_or(CredentialError::NoHome)?;
        Ok(Self::new(dir, Keychain::default())
            .with_env(|name| std::env::var(name).ok())
            .with_opencode_auth_files(opencode_cli_auth_files()))
    }

    /// Lê as variáveis de ambiente com `lookup`, no lugar de nenhuma.
    #[must_use]
    pub fn with_env(
        mut self,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.env = Box::new(lookup);
        self
    }

    /// Procura as chaves do `OpenCode` nestes `auth.json` do CLI dele, na ordem dada.
    #[must_use]
    pub fn with_opencode_auth_files(mut self, files: impl IntoIterator<Item = PathBuf>) -> Self {
        self.opencode_auth = files.into_iter().collect();
        self
    }

    /// A credencial que o provider deve usar: a da primeira variável de ambiente definida, senão a
    /// guardada e, no `OpenCode`, a do `auth.json` do CLI.
    ///
    /// Uma variável vazia não conta. As variáveis valem mesmo quando o arquivo não decifra; sem
    /// variável, o erro do arquivo volta.
    pub fn resolve(&self, provider: &ProviderId) -> Result<Option<Resolved>, CredentialError> {
        self.resolve_with(provider, provider.env_vars())
    }

    /// Como [`Credentials::resolve`], lendo `variables` no lugar das variáveis do provider. Serve
    /// aos providers custom, cuja variável vem do preset.
    pub fn resolve_with(
        &self,
        provider: &ProviderId,
        variables: &[&'static str],
    ) -> Result<Option<Resolved>, CredentialError> {
        if let Some(key) = self.resolve_env(variables) {
            return Ok(Some(key));
        }
        if let Some(credential) = self.get(provider)? {
            return Ok(Some(Resolved {
                credential,
                source: Source::Stored,
            }));
        }
        let cli_id = match provider {
            ProviderId::OpenCodeZen => "opencode",
            ProviderId::OpenCodeGo => "opencode-go",
            _ => return Ok(None),
        };
        Ok(
            opencode::key(&self.opencode_auth, cli_id).map(|(key, file)| Resolved {
                credential: Credential::api_key(key),
                source: Source::OpenCodeCli(file),
            }),
        )
    }

    fn resolve_env(&self, variables: &[&'static str]) -> Option<Resolved> {
        variables.iter().find_map(|&variable| {
            let value = (self.env)(variable)?;
            let value = value.trim();
            (!value.is_empty()).then(|| Resolved {
                credential: Credential::api_key(value),
                source: Source::Environment(variable),
            })
        })
    }

    /// Resolves an endpoint and its key from the same encrypted snapshot.
    pub fn resolve_custom(
        &self,
        id: &str,
        endpoint: &str,
        variables: &[&'static str],
        allow_legacy: bool,
    ) -> Result<Option<Resolved>, CredentialError> {
        let provider = ProviderId::Custom(id.to_owned());
        let slot = provider.name();
        let mut document: Document = self.store.read()?;
        let stored = document
            .credentials
            .remove(slot.as_ref())
            .map(|credential| Resolved {
                credential,
                source: Source::Stored,
            });
        let missing = || CredentialError::MissingCustomKey {
            provider: provider.clone(),
        };
        if let Some(bound) = document.custom_endpoints.get(slot.as_ref()) {
            return stored
                .filter(|_| bound == endpoint.trim_end_matches('/'))
                .map(Some)
                .ok_or_else(missing);
        }
        let legacy = self.resolve_env(variables).or(stored);
        if !allow_legacy && legacy.is_some() {
            return Err(missing());
        }
        Ok(legacy)
    }

    /// Binds the slot to one endpoint and atomically replaces or removes its credential.
    pub fn set_custom_key(
        &self,
        id: &str,
        endpoint: &str,
        key: Option<String>,
    ) -> Result<(), CredentialError> {
        let slot = ProviderId::Custom(id.to_owned()).name().into_owned();
        self.store.update(true, |document: &mut Document| {
            document
                .custom_endpoints
                .insert(slot.clone(), endpoint.trim_end_matches('/').to_owned());
            if let Some(key) = key {
                document.credentials.insert(slot, Credential::api_key(key));
            } else {
                document.credentials.remove(&slot);
            }
            true
        })
    }

    /// The bound slots for which the person needs to supply a key.
    pub fn missing_custom_keys(&self) -> Result<Vec<String>, CredentialError> {
        let document: Document = self.store.read()?;
        Ok(document
            .custom_endpoints
            .keys()
            .filter(|slot| !document.credentials.contains_key(*slot))
            .filter_map(|slot| slot.strip_prefix("custom:").map(str::to_owned))
            .collect())
    }

    /// The first of the provider's environment variables with a value, and the value, as
    /// "Paste API key from environment variable" takes it (#228). A blank value does not count.
    pub fn env_key(&self, provider: &ProviderId) -> Option<(&'static str, String)> {
        provider.env_vars().iter().find_map(|&variable| {
            let value = (self.env)(variable)?;
            let value = value.trim();
            (!value.is_empty()).then(|| (variable, value.to_owned()))
        })
    }

    /// The key the `OpenCode` CLI keeps for the provider in its `auth.json`, as "Import Existing
    /// Key" takes it (#228): as the reference's `read_opencode_api_keys`, only the keys of
    /// `OpenCode` Zen and `OpenCode` Go, in the first file that has one.
    pub fn opencode_key(&self, provider: &ProviderId) -> Option<String> {
        let cli_id = match provider {
            ProviderId::OpenCodeZen => "opencode",
            ProviderId::OpenCodeGo => "opencode-go",
            _ => return None,
        };
        opencode::key(&self.opencode_auth, cli_id).map(|(key, _)| key)
    }

    /// O arquivo cifrado.
    pub fn path(&self) -> &Path {
        self.store.path()
    }

    /// A credencial guardada do provider.
    pub fn get(&self, provider: &ProviderId) -> Result<Option<Credential>, CredentialError> {
        let mut document: Document = self.store.read()?;
        Ok(document.credentials.remove(provider.name().as_ref()))
    }

    /// Os segredos das credenciais guardadas, por provider, numa leitura só do arquivo: a chave de
    /// API, ou o access token e o refresh token de um login. Serve à redação, que os troca pelo
    /// marcador.
    pub fn stored_secrets(&self) -> Result<Vec<(ProviderId, Vec<String>)>, CredentialError> {
        let document: Document = self.store.read()?;
        Ok(document
            .credentials
            .into_iter()
            .filter_map(|(slot, credential)| {
                let secrets = match credential {
                    Credential::ApiKey { key } => vec![key],
                    Credential::OAuth(tokens) => tokens
                        .access_token
                        .into_iter()
                        .chain([tokens.refresh_token])
                        .collect(),
                };
                Some((ProviderId::from_name(&slot)?, secrets))
            })
            .collect())
    }

    /// Os providers custom com credencial guardada, em ordem de id, sem expor as chaves.
    pub fn custom_providers(&self) -> Result<Vec<ProviderId>, CredentialError> {
        let document: Document = self.store.read()?;
        Ok(document
            .credentials
            .keys()
            .filter_map(|slot| slot.strip_prefix("custom:"))
            .map(|id| ProviderId::Custom(id.to_owned()))
            .collect())
    }

    /// Guarda a credencial do provider, no lugar da que houver.
    ///
    /// Ler, decidir e gravar acontece com o arquivo travado: outro processo do Trama que grave ao
    /// mesmo tempo espera este terminar.
    pub fn set(
        &self,
        provider: &ProviderId,
        credential: Credential,
    ) -> Result<(), CredentialError> {
        self.store.update(true, |document: &mut Document| {
            document
                .credentials
                .insert(provider.name().into_owned(), credential);
            true
        })
    }

    /// Apaga a credencial guardada do provider, com o arquivo travado como em
    /// [`Credentials::set`]. Sem credencial, não faz nada.
    pub fn remove(&self, provider: &ProviderId) -> Result<(), CredentialError> {
        self.store.update(false, |document: &mut Document| {
            document
                .credentials
                .remove(provider.name().as_ref())
                .is_some()
        })
    }
}

/// A chave de API que o provider manda, resolvida fora do runtime: ler o keychain pode esperar a
/// pessoa liberar o acesso.
///
/// Sem chave, com o arquivo indisponível ou com um login no lugar da chave, o request falha como
/// `Authentication`, sem chegar ao provider.
pub(crate) async fn api_key(
    credentials: Arc<Credentials>,
    provider: ProviderId,
) -> Result<String, Failure> {
    let variables = provider.env_vars();
    if let Some(key) = optional_api_key(credentials, provider.clone(), variables).await? {
        return Ok(key);
    }
    let message = match variables {
        [] => format!("nenhuma chave de API para {provider}: guarde uma nas credenciais do Trama"),
        vars => format!(
            "nenhuma chave de API para {provider}: defina {} ou guarde uma nas credenciais do Trama",
            vars.join(" ou ")
        ),
    };
    Err(Failure::new(FailureCategory::Authentication, None, message))
}

/// Como [`api_key`], lendo `variables` no lugar das variáveis do provider, e sem falhar quando
/// não há chave: o request vai sem.
pub(crate) async fn optional_api_key(
    credentials: Arc<Credentials>,
    provider: ProviderId,
    variables: &'static [&'static str],
) -> Result<Option<String>, Failure> {
    request_api_key(provider, move |provider| {
        credentials.resolve_with(provider, variables)
    })
    .await
}

pub(crate) async fn request_api_key(
    provider: ProviderId,
    resolve: impl FnOnce(&ProviderId) -> Result<Option<Resolved>, CredentialError> + Send + 'static,
) -> Result<Option<String>, Failure> {
    let resolved = {
        let provider = provider.clone();
        tokio::task::spawn_blocking(move || resolve(&provider))
            .await
            .map_err(|error| {
                Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("a leitura das credenciais parou: {error}"),
                )
            })?
    };
    let message = match resolved {
        Ok(Some(Resolved {
            credential: Credential::ApiKey { key },
            ..
        })) => return Ok(Some(key)),
        Ok(None) => return Ok(None),
        Ok(Some(Resolved {
            credential: Credential::OAuth(_),
            ..
        })) => format!(
            "a credencial guardada para {provider} é um login por assinatura, não uma chave de API"
        ),
        Err(error @ CredentialError::MissingCustomKey { .. }) => error.to_string(),
        Err(error) => format!("não foi possível ler a chave de {provider}: {error}"),
    };
    Err(Failure::new(FailureCategory::Authentication, None, message))
}
