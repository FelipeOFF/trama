//! O `OpenRouter`, pela Chat Completions (F17).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use tokio_util::sync::CancellationToken;

use crate::chat::{ChatCompletions, Listing};
use crate::credentials::{Credentials, ProviderId};
use crate::request_credential::RequestCredential;
use crate::{EventStream, Failure, Model, ModelsFuture, Provider, Request, RetryPolicy};

/// O endereço base da API do `OpenRouter`, com a versão.
pub const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";

/// Os headers com que o Trama se identifica ao `OpenRouter`, com o nome dele (F20). Sem
/// `http-referer`: nenhum dado da conta nem do repositório sai do computador (F31).
const IDENTIFICATION: [(&str, &str); 2] = [
    ("x-openrouter-title", "Trama"),
    ("x-openrouter-categories", "programming-app"),
];

/// O `OpenRouter`, com uma chave de API e um endereço base.
#[derive(Clone)]
pub struct OpenRouter {
    chat: ChatCompletions,
}

impl OpenRouter {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_credential(RequestCredential::Key(api_key.into()))
    }

    /// O provider no endereço padrão, com a chave resolvida nas credenciais a cada request:
    /// `OPENROUTER_API_KEY`, senão a chave guardada.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        Self::with_credential(RequestCredential::Credentials(
            credentials,
            ProviderId::OpenRouter,
        ))
    }

    fn with_credential(credential: RequestCredential) -> Self {
        let mut chat = ChatCompletions::new("OpenRouter", DEFAULT_BASE_URL, credential);
        for (name, value) in IDENTIFICATION {
            chat.add_static_header(name, value);
        }
        chat.send_cache_markers();
        Self { chat }
    }

    /// Troca o endereço base, que já leva a versão (`…/v1`), para um proxy ou o servidor local
    /// dos testes.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.chat.set_base_url(base_url.into());
        self
    }

    /// Routes the requests as the settings ask (#228): only to the providers `only`, when it has
    /// any, and in the order `sort`, as `throughput`, when it is given. Without either, the
    /// requests carry no preference and the account's defaults hold.
    #[must_use]
    pub fn with_routing(mut self, only: Vec<String>, sort: Option<String>) -> Self {
        let mut routing = serde_json::Map::new();
        if !only.is_empty() {
            routing.insert("only".to_owned(), serde_json::Value::from(only));
        }
        if let Some(sort) = sort {
            routing.insert("sort".to_owned(), serde_json::Value::String(sort));
        }
        if !routing.is_empty() {
            self.chat
                .set_body_field("provider", serde_json::Value::Object(routing));
        }
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    #[must_use]
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.chat.set_connect_timeout(connect_timeout);
        self
    }

    /// Troca a política de retry.
    #[must_use]
    pub const fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.chat.set_retry(retry);
        self
    }

    /// Os modelos da listagem, com o nome, a janela de contexto e o limite de saída que ela
    /// informa.
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let listing: Listing<Listed> = self.chat.get("/models").await?;
        Ok(listing.data.into_iter().map(Listed::into_model).collect())
    }
}

/// Um modelo da listagem do `OpenRouter`.
#[derive(Debug, Deserialize)]
struct Listed {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    context_length: Option<u64>,
    #[serde(default)]
    top_provider: Option<TopProvider>,
    #[serde(default)]
    architecture: Option<Architecture>,
}

#[derive(Debug, Deserialize)]
struct Architecture {
    #[serde(default)]
    input_modalities: Option<Vec<String>>,
}

/// O provider principal do modelo no `OpenRouter`, que dá o limite de saída.
#[derive(Debug, Deserialize)]
struct TopProvider {
    #[serde(default)]
    max_completion_tokens: Option<u32>,
}

impl Listed {
    fn into_model(self) -> Model {
        let mut model = Model::new(self.id);
        if let Some(name) = self.name {
            model.display_name = name;
        }
        // O `context_length` do OpenRouter é o total da conversa, com a resposta.
        model.context_window = self.context_length;
        model.output_in_window = true;
        model.max_output_tokens = self
            .top_provider
            .and_then(|provider| provider.max_completion_tokens);
        if let Some(inputs) = self.architecture.and_then(|arch| arch.input_modalities) {
            model.images = inputs.iter().any(|input| input == "image");
        }
        model
    }
}

impl fmt::Debug for OpenRouter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A chave fica fora do Debug para não vazar em log.
        f.debug_struct("OpenRouter").finish_non_exhaustive()
    }
}

impl Provider for OpenRouter {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        self.chat.stream(request, cancel)
    }
}
