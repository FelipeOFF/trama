//! O GitHub Copilot: o login pelo device flow do GitHub, com os tipos de [`crate::login`], e os
//! modelos do Copilot, cada um pela API que ele aceita (F17, F18).

mod login;
mod models;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use tokio_util::sync::CancellationToken;
use trama_core::{ContentBlock, Role};

use crate::chat::{ChatCompletions, Listing};
use crate::credentials::Credentials;
use crate::headers::InvalidHeader;
use crate::openai::Dialect;
use crate::request_credential::RequestCredential;
use crate::stream;
use crate::{
    Anthropic, Api, EventStream, Failure, Intent, Model, ModelsFuture, OpenAi, Provider, Request,
    RetryPolicy, Thinking,
};
use login::Session;

pub use login::{CLIENT_ID, Login};

/// O endpoint da API do Copilot quando o GitHub não informa outro.
pub const DEFAULT_API_URL: &str = "https://api.githubcopilot.com";

/// O beta que o Copilot pede na Messages com raciocínio por orçamento, como na referência.
const INTERLEAVED_THINKING: &[&str] = &["interleaved-thinking-2025-05-14"];

/// Com que o Trama se identifica ao GitHub e ao Copilot, no `user-agent` e no `Editor-Version`
/// (F20).
const USER_AGENT: &str = concat!("Trama/", env!("CARGO_PKG_VERSION"));

/// A versão da API do Copilot que o Trama fala, a da referência.
const API_VERSION: &str = "2025-10-01";

/// Os headers de todo request à API do Copilot, inclusive a listagem.
const IDENTITY: [(&str, &str); 3] = [
    ("editor-version", USER_AGENT),
    ("user-agent", USER_AGENT),
    ("x-github-api-version", API_VERSION),
];

/// Onde fica o GitHub da pessoa: o site, onde ela entra, e a API, onde fica o GraphQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHub {
    web_url: String,
    api_url: String,
}

impl GitHub {
    /// O github.com.
    pub fn dotcom() -> Self {
        GitHub::at("https://github.com", "https://api.github.com")
    }

    /// Um GitHub Enterprise com residência de dados, pelo host do site (`empresa.ghe.com`): o site
    /// em `https://{host}` e a API em `https://api.{host}`. Aceita o host com `https://`, barra
    /// ou caminho, como a pessoa copia do navegador.
    pub fn enterprise(host: &str) -> Self {
        let host = host.trim();
        let host = host
            .strip_prefix("https://")
            .or_else(|| host.strip_prefix("http://"))
            .unwrap_or(host);
        let host = host.split('/').next().unwrap_or(host).to_ascii_lowercase();
        GitHub::at(format!("https://{host}"), format!("https://api.{host}"))
    }

    /// O GitHub nestes endereços do site e da API, como um proxy ou o servidor local dos testes.
    pub fn at(web_url: impl Into<String>, api_url: impl Into<String>) -> Self {
        GitHub {
            web_url: web_url.into().trim_end_matches('/').to_owned(),
            api_url: api_url.into().trim_end_matches('/').to_owned(),
        }
    }

    /// O endereço do site, onde a pessoa entra e o token é renovado.
    pub fn web_url(&self) -> &str {
        &self.web_url
    }

    /// O endereço da API, onde fica o GraphQL.
    pub fn api_url(&self) -> &str {
        &self.api_url
    }

    fn web(&self, path: &str) -> String {
        format!("{}{path}", self.web_url)
    }

    fn graphql_url(&self) -> String {
        format!("{}/graphql", self.api_url)
    }
}

impl Default for GitHub {
    fn default() -> Self {
        GitHub::dotcom()
    }
}

/// O GitHub Copilot, com o token do login ou de `GH_COPILOT_TOKEN`.
#[derive(Clone)]
pub struct Copilot {
    login: Login,
    chat: ChatCompletions,
    responses: OpenAi,
    messages: Anthropic,
    /// A API de cada modelo, pela última listagem.
    apis: Arc<Mutex<HashMap<String, Api>>>,
}

impl Copilot {
    /// O provider com o login, que dá o token e o endpoint de cada request.
    pub fn new(login: Login) -> Self {
        let mut chat =
            ChatCompletions::new("GitHub Copilot", DEFAULT_API_URL, RequestCredential::None);
        chat.send_thinking_budget();
        let mut responses = OpenAi::compatible(DEFAULT_API_URL.to_owned(), RequestCredential::None);
        responses.set_dialect(Dialect::Copilot);
        let mut messages = Anthropic::with_credential(RequestCredential::None).with_only_bearer();
        for (name, value) in IDENTITY {
            add_fixed(chat.add_header(name, value));
            add_fixed(responses.add_header(name, value));
            add_fixed(messages.add_header(name, value));
        }
        Copilot {
            login,
            chat,
            responses,
            messages,
            apis: Arc::default(),
        }
    }

    /// O provider com o login do github.com guardado em `credentials`.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        Copilot::new(Login::new(credentials))
    }

    /// Troca a política de retry.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.chat.set_retry(retry);
        self.responses = self.responses.with_retry(retry);
        self.messages = self.messages.with_retry(retry);
        self
    }

    /// A Chat Completions no endpoint e com o token da sessão.
    fn chat(&self, session: &Session) -> ChatCompletions {
        let mut chat = self.chat.clone();
        chat.set_base_url(session.api_url.clone());
        chat.set_credential(RequestCredential::Key(session.token.clone()));
        chat
    }

    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let session = self.login.session().await?;
        self.list(&session).await
    }

    /// Os modelos da listagem, guardando a API de cada um para os requests.
    async fn list(&self, session: &Session) -> Result<Vec<Model>, Failure> {
        let listing: Listing<models::Listed> = self.chat(session).get("/models").await?;
        let models = models::chat_models(listing.data);
        let mut apis = self.apis.lock().unwrap_or_else(PoisonError::into_inner);
        apis.clear();
        apis.extend(
            models
                .iter()
                .filter_map(|model| Some((model.id.clone(), model.api?))),
        );
        Ok(models)
    }

    /// A API do modelo, pela listagem; um modelo que ainda não foi visto pede a listagem.
    async fn api_of(&self, model: &str, session: &Session) -> Result<Option<Api>, Failure> {
        if let Some(api) = self.known_api(model) {
            return Ok(Some(api));
        }
        self.list(session).await?;
        Ok(self.known_api(model))
    }

    fn known_api(&self, model: &str) -> Option<Api> {
        let apis = self.apis.lock().unwrap_or_else(PoisonError::into_inner);
        apis.get(model).copied()
    }
}

impl fmt::Debug for Copilot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // O token fica fora do Debug para não vazar em log.
        f.debug_struct("Copilot")
            .field("login", &self.login)
            .finish_non_exhaustive()
    }
}

impl Provider for Copilot {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let provider = self.clone();
        stream::forward(cancel.clone(), async move {
            let session = provider.login.session().await?;
            let credential = RequestCredential::Key(session.token.clone());
            let headers = intent_headers(&request);
            let stream = match provider.api_of(&request.model, &session).await? {
                Some(Api::Responses) => {
                    let mut responses = provider.responses.clone().with_base_url(&session.api_url);
                    responses.set_credential(credential);
                    for (name, value) in headers {
                        add_fixed(responses.add_header(name, value));
                    }
                    responses.stream(request, cancel)
                }
                Some(Api::Messages) => {
                    let mut messages = provider.messages.clone().with_base_url(&session.api_url);
                    messages.set_credential(credential);
                    // O beta só vai com o raciocínio por orçamento; o adaptativo não pede beta.
                    let budget = matches!(request.thinking, Thinking::Budget { .. });
                    messages.set_betas(if budget { INTERLEAVED_THINKING } else { &[] });
                    for (name, value) in headers {
                        add_fixed(messages.add_header(name, value));
                    }
                    messages.stream(request, cancel)
                }
                _ => {
                    let mut chat = provider.chat(&session);
                    for (name, value) in headers {
                        add_fixed(chat.add_header(name, value));
                    }
                    chat.stream(request, cancel)
                }
            };
            Ok(stream)
        })
    }
}

/// Os headers que dizem ao Copilot quem iniciou o request de modelo e para quê, como na
/// referência. Só o request que responde a um prompt que a pessoa acabou de mandar numa conversa
/// sai como `user`; a continuação depois de um tool result ou do assistant, o resumo e a mensagem
/// de commit saem como `agent` (F33).
fn intent_headers(request: &Request) -> [(&'static str, &'static str); 3] {
    let intent = match request.intent {
        Intent::Conversation => "conversation-agent",
        Intent::Summary => "conversation-panel",
        Intent::CommitMessage => "conversation-other",
    };
    let initiator = if request.intent == Intent::Conversation && answers_a_prompt(request) {
        "user"
    } else {
        "agent"
    };
    [
        ("x-initiator", initiator),
        ("x-interaction-type", intent),
        ("openai-intent", intent),
    ]
}

/// Se a última mensagem é um prompt da pessoa, e não a volta de um tool result.
fn answers_a_prompt(request: &Request) -> bool {
    request.messages.last().is_some_and(|message| {
        message.role == Role::User
            && !message
                .content
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolResult { .. }))
    })
}

/// Os headers do Copilot são fixos e sempre válidos.
fn add_fixed(added: Result<(), InvalidHeader>) {
    added.expect("os headers fixos do Copilot são válidos");
}
