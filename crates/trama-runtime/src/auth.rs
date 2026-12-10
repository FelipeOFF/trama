//! As credenciais e os logins de uma instância (H09): as chaves de API, os logins por assinatura
//! e o login do Claude Agent.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;

use trama_acp::install::{Installation, Installer};
use trama_acp::{EXECUTABLE_ENV, login_shell_environment_within, user_shell};
use trama_llm::credentials::{Credential, Credentials, Resolved, Source};

pub use trama_acp::{
    Account, Agent, AuthMethod, AuthMethodKind, AuthState, AuthStatus, Error as AgentError,
    LoginCommand,
};
pub use trama_llm::chatgpt::ChatGptLogin;
pub use trama_llm::copilot::{GitHub, Login as CopilotLogin};
pub use trama_llm::credentials::ProviderId;
pub use trama_llm::grok::GrokLogin;
pub use trama_llm::login::{DeviceCode, DevicePolling, LoginError, SignIn};

use crate::environments::EnvironmentName;
use crate::options::EnvLookup;
use crate::providers::{self, LoginSettings};
use crate::settings::{Scope, Settings};
use crate::{Instance, Options, RuntimeError, credentials};

/// Os providers com credencial, na ordem em que o status os mostra. A `TypeSafe` não é provider de
/// modelo: a chave dela é a do Jev, que compacta a thread (H25).
pub const PROVIDERS: [ProviderId; 11] = [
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

/// O nome do Claude Agent nos comandos.
pub const CLAUDE_AGENT: &str = "claude-agent";

/// O prefixo do alvo de um ambiente remoto, `env:<nome>`.
pub const ENVIRONMENT_PREFIX: &str = "env:";

/// A variável que troca o emissor do login do `ChatGPT`, como um proxy ou o servidor local dos
/// testes.
pub const CHATGPT_ISSUER_VAR: &str = "TRAMA_CHATGPT_ISSUER";
/// A variável que troca as portas do retorno do login do `ChatGPT` por uma só.
pub const CHATGPT_CALLBACK_PORT_VAR: &str = "TRAMA_CHATGPT_CALLBACK_PORT";
/// A variável que troca o emissor do login do Grok.
pub const GROK_ISSUER_VAR: &str = "TRAMA_GROK_ISSUER";
/// A variável que troca o site do GitHub do login do Copilot.
pub const GITHUB_URL_VAR: &str = "TRAMA_GITHUB_URL";
/// A variável que troca a API do GitHub do login do Copilot.
pub const GITHUB_API_URL_VAR: &str = "TRAMA_GITHUB_API_URL";

/// O que um comando de login trata: a credencial de um provider, o Claude Agent ou a senha ou a
/// chave própria de um ambiente remoto (R08).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthTarget {
    Provider(ProviderId),
    ClaudeAgent,
    Environment(EnvironmentName),
}

impl AuthTarget {
    /// O alvo pelo nome que a pessoa usa: o do provider, `custom:<id>` para um provider custom,
    /// `claude-agent` ou `env:<nome>` para um ambiente, com um nome que vale.
    pub fn parse(name: &str) -> Option<Self> {
        if let Some(environment) = name.strip_prefix(ENVIRONMENT_PREFIX) {
            return environment.parse().ok().map(Self::Environment);
        }
        if name == CLAUDE_AGENT {
            return Some(Self::ClaudeAgent);
        }
        if let Some(id) = name.strip_prefix("custom:").filter(|id| !id.is_empty()) {
            return Some(Self::Provider(ProviderId::Custom(id.to_owned())));
        }
        PROVIDERS
            .into_iter()
            .find(|provider| provider_name(provider) == name)
            .map(Self::Provider)
    }
}

/// O nome com que a pessoa chama o provider nos comandos.
pub fn provider_name(provider: &ProviderId) -> String {
    provider.name().into_owned()
}

/// Como a pessoa entra num provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginKind {
    /// Guardando uma chave de API.
    ApiKey,
    /// Pelo navegador, com OAuth e PKCE: o `ChatGPT`.
    Browser,
    /// Com um código de dispositivo: o Grok e o Copilot.
    DeviceCode,
}

/// Como a pessoa entra no provider.
pub const fn login_kind(provider: &ProviderId) -> LoginKind {
    match provider {
        ProviderId::ChatGpt => LoginKind::Browser,
        ProviderId::Grok | ProviderId::Copilot => LoginKind::DeviceCode,
        _ => LoginKind::ApiKey,
    }
}

/// De onde vem a credencial que um provider usa.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Found {
    /// Da variável de ambiente com este nome, que passa na frente do que está guardado.
    Environment(&'static str),
    /// Uma chave de API guardada.
    StoredKey,
    /// Um login por assinatura guardado, com a conta quando o emissor a informa.
    StoredLogin { account: Option<String> },
    /// O `auth.json` do CLI do `OpenCode`, neste caminho.
    OpenCodeCli(PathBuf),
}

/// A credencial de um provider no status.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CredentialStatus {
    pub provider: ProviderId,
    /// De onde vem a credencial, `None` sem nenhuma, ou por que ela não pôde ser lida.
    pub found: Result<Option<Found>, String>,
}

/// As credenciais e os logins de uma instância. Os clones dividem as credenciais.
#[derive(Clone)]
pub struct Auth {
    instance: Instance,
    credentials: Arc<Credentials>,
    env: EnvLookup,
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Auth")
            .field("instance", &self.instance)
            .field("credentials", &self.credentials)
            .finish_non_exhaustive()
    }
}

impl Auth {
    /// As credenciais guardadas no diretório da instância, com o ambiente, a chave de cifra e a
    /// pasta home de `options`.
    pub fn new(instance: Instance, options: &Options) -> Self {
        let credentials = Arc::new(credentials::for_instance(
            &instance,
            &options.env,
            options.keys.clone(),
            options.home.as_deref(),
        ));
        Self {
            instance,
            credentials,
            env: options.env.clone(),
        }
    }

    /// The logins of a runtime, on its credentials and its environment, as the app signs in
    /// from its window (#214).
    pub(crate) const fn on(
        instance: Instance,
        credentials: Arc<Credentials>,
        env: EnvLookup,
    ) -> Self {
        Self {
            instance,
            credentials,
            env,
        }
    }

    /// De onde vem a credencial de cada provider de [`PROVIDERS`], seguido dos custom guardados
    /// em ordem de id.
    pub async fn status(&self) -> Vec<CredentialStatus> {
        let status = self.blocking(|credentials| {
            // Se o arquivo não pode ser lido, os providers abaixo mostram o motivo.
            let custom = credentials.custom_providers().unwrap_or_default();
            Ok(PROVIDERS
                .into_iter()
                .chain(custom)
                .map(|provider| {
                    let found = credentials
                        .resolve(&provider)
                        .map(|resolved| resolved.map(found))
                        .map_err(|error| error.to_string());
                    CredentialStatus { provider, found }
                })
                .collect())
        });
        status.await.unwrap_or_default()
    }

    /// De onde vem a credencial que o provider usa, se há uma.
    pub async fn credential(&self, provider: &ProviderId) -> Result<Option<Found>, RuntimeError> {
        let provider = provider.clone();
        self.blocking(move |credentials| Ok(credentials.resolve(&provider)?.map(found)))
            .await
    }

    /// Guarda a chave de API do provider, no lugar da credencial guardada que houver.
    pub async fn store_key(&self, provider: &ProviderId, key: &str) -> Result<(), RuntimeError> {
        let (provider, key) = (provider.clone(), key.trim().to_owned());
        self.blocking(move |credentials| Ok(credentials.set(&provider, Credential::api_key(key))?))
            .await
    }

    /// Apaga a credencial guardada do provider e diz se havia uma.
    pub async fn remove(&self, provider: &ProviderId) -> Result<bool, RuntimeError> {
        let provider = provider.clone();
        self.blocking(move |credentials| {
            let stored = credentials.get(&provider)?.is_some();
            if stored {
                credentials.remove(&provider)?;
            }
            Ok(stored)
        })
        .await
    }

    /// O login do `ChatGPT` pelo navegador, guardado nas credenciais da instância. O emissor e a
    /// porta do retorno vêm de [`CHATGPT_ISSUER_VAR`] e [`CHATGPT_CALLBACK_PORT_VAR`], senão de
    /// `providers.chatgpt.issuer` e `providers.chatgpt.callback_port` (#226).
    pub fn chatgpt(&self) -> ChatGptLogin {
        let settings = self.login_settings(ProviderId::ChatGpt);
        let login = ChatGptLogin::new(Arc::clone(&self.credentials));
        let login = match self.var(CHATGPT_ISSUER_VAR).or(settings.issuer) {
            Some(issuer) => login.with_issuer(issuer),
            None => login,
        };
        let port = self
            .var(CHATGPT_CALLBACK_PORT_VAR)
            .and_then(|port| port.trim().parse::<u16>().ok())
            .filter(|&port| port != 0)
            .or(settings.callback_port);
        match port {
            Some(port) => login.with_callback_ports([port]),
            None => login,
        }
    }

    /// O login do Grok com código de dispositivo, guardado nas credenciais da instância, com o
    /// emissor de [`GROK_ISSUER_VAR`], senão de `providers.grok.issuer` (#226).
    pub fn grok(&self) -> GrokLogin {
        let settings = self.login_settings(ProviderId::Grok);
        let login = GrokLogin::new(Arc::clone(&self.credentials));
        match self.var(GROK_ISSUER_VAR).or(settings.issuer) {
            Some(issuer) => login.with_issuer(issuer),
            None => login,
        }
    }

    /// What the login of `provider` reads from the instance's settings. A file that cannot be
    /// read leaves the login on its defaults, with a warning in the log.
    fn login_settings(&self, provider: ProviderId) -> LoginSettings {
        Settings::load([(Scope::Instance, self.instance.settings())])
            .and_then(|settings| providers::login_settings(&provider.name(), &settings))
            .unwrap_or_else(|error| {
                tracing::warn!(%error, provider = %provider.name(), "the login has its default settings");
                LoginSettings::default()
            })
    }

    /// O login do GitHub Copilot com código de dispositivo, guardado nas credenciais da instância.
    /// O site e a API vêm do ambiente ou das settings `providers.copilot`.
    pub fn copilot(&self) -> CopilotLogin {
        let settings = self.login_settings(ProviderId::Copilot);
        CopilotLogin::new(Arc::clone(&self.credentials)).with_github(providers::copilot_github(
            &self.env,
            settings.github_url,
            settings.github_api_url,
        ))
    }

    /// O Claude Agent da instância, aceso com o ambiente do login shell da pessoa (G06): o
    /// executável de `TRAMA_CLAUDE_ACP_EXECUTABLE` ou o instalado no diretório da instância. Sem
    /// instalação, instala quando `install` pede; senão, volta `None`.
    pub async fn claude_agent(&self, install: bool) -> Result<Option<Agent>, RuntimeError> {
        let installer = Installer::new(self.instance.agents());
        let installed = match self.var(EXECUTABLE_ENV) {
            Some(path) => Some(Installation::from_override(OsStr::new(&path))?),
            None => installer.current(),
        };
        if installed.is_none() && !install {
            return Ok(None);
        }
        let patience = crate::login_shell_timeout(&self.instance);
        let environment = login_shell_environment_within(&user_shell(), patience).await?;
        let installation = match installed {
            Some(installation) => installation,
            None => installer
                .environment(environment.clone())
                .install()
                .await
                .map_err(AgentError::from)?,
        };
        Ok(Some(installation.environment(environment).start().await?))
    }

    /// A variável de ambiente, se definida e não vazia.
    fn var(&self, name: &str) -> Option<String> {
        nonempty_var(&self.env, name)
    }

    /// Roda `operation` com as credenciais fora do runtime: o keychain pode esperar a pessoa.
    async fn blocking<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Credentials) -> Result<T, RuntimeError> + Send + 'static,
    ) -> Result<T, RuntimeError> {
        let credentials = Arc::clone(&self.credentials);
        match tokio::task::spawn_blocking(move || operation(&credentials)).await {
            Ok(result) => result,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }
}

pub(crate) fn nonempty_var(env: &EnvLookup, name: &str) -> Option<String> {
    env(name).filter(|value| !value.trim().is_empty())
}

pub(crate) fn found(resolved: Resolved) -> Found {
    match (resolved.source, resolved.credential) {
        (Source::Environment(variable), _) => Found::Environment(variable),
        (Source::OpenCodeCli(path), _) => Found::OpenCodeCli(path),
        (Source::Stored, Credential::ApiKey { .. }) => Found::StoredKey,
        (Source::Stored, Credential::OAuth(tokens)) => Found::StoredLogin {
            account: tokens.account_id,
        },
    }
}
