//! O cliente do Jev: monta o request, entrega pelo transporte e valida a resposta.

use std::future::Future;

use serde_json::Value;

use crate::{
    CompactOptions, CompactResult, CompactionState, JevAsker, JevError, JevQuestions, JevRequest,
    JevResponse, Message, RequestParams, build_request, compact, parse_response, questions_value,
};

/// O status e o corpo de uma resposta HTTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportResponse {
    pub status: u16,
    pub body: String,
}

/// Quem entrega o request ao System One. O [`HttpTransport`] fala HTTP de verdade; os testes
/// injetam um falso.
pub trait Transport: Sync {
    fn send(
        &self,
        request: &JevRequest,
    ) -> impl Future<Output = Result<TransportResponse, JevError>> + Send;
}

/// O transporte HTTP, sobre um cliente `reqwest` que quem chama pode compartilhar.
#[derive(Debug, Clone, Default)]
pub struct HttpTransport {
    client: reqwest::Client,
}

impl HttpTransport {
    pub const fn new(client: reqwest::Client) -> Self {
        Self { client }
    }
}

fn transport_error(error: &reqwest::Error) -> JevError {
    JevError::Transport(error.to_string())
}

impl Transport for HttpTransport {
    async fn send(&self, request: &JevRequest) -> Result<TransportResponse, JevError> {
        let mut builder = self.client.post(&request.url).body(request.body.clone());
        for (name, value) in &request.headers {
            builder = builder.header(*name, value);
        }
        let response = builder
            .send()
            .await
            .map_err(|error| transport_error(&error))?;
        let status = response.status().as_u16();
        let body = response
            .text()
            .await
            .map_err(|error| transport_error(&error))?;
        Ok(TransportResponse { status, body })
    }
}

/// A chave, o modelo e o endpoint do cliente. A chave vem de quem chama: o crate não lê o
/// ambiente nem as credenciais guardadas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JevClientOptions {
    pub api_key: Option<String>,
    /// Sem ele, [`DEFAULT_MODEL`](crate::DEFAULT_MODEL).
    pub model: Option<String>,
    /// Sem ela, [`SYSTEM_ONE_URL`](crate::SYSTEM_ONE_URL).
    pub base_url: Option<String>,
}

/// Pergunta ao Jev pelo transporte.
#[derive(Debug, Clone)]
pub struct JevClient<T> {
    options: JevClientOptions,
    transport: T,
}

impl<T: Transport> JevClient<T> {
    pub const fn new(options: JevClientOptions, transport: T) -> Self {
        Self { options, transport }
    }

    /// Uma chamada com qualquer estado e quaisquer perguntas em JSON. Falha sem chave, antes de
    /// qualquer request.
    pub async fn ask_json(
        &self,
        state: &Value,
        questions: &Value,
    ) -> Result<JevResponse, JevError> {
        let api_key = self
            .options
            .api_key
            .as_deref()
            .filter(|key| !key.is_empty())
            .ok_or(JevError::MissingApiKey)?;
        let params = RequestParams {
            api_key,
            model: self.options.model.as_deref(),
            base_url: self.options.base_url.as_deref(),
        };
        let request = build_request(&params, state, questions);
        let response = self.transport.send(&request).await?;
        let ok = (200..300).contains(&response.status);
        parse_response(response.status, ok, &response.body)
    }
}

impl<T: Transport> JevAsker for JevClient<T> {
    async fn ask(
        &self,
        state: &CompactionState,
        questions: &JevQuestions,
    ) -> Result<JevResponse, JevError> {
        self.ask_json(&Value::from(state), &questions_value(questions))
            .await
    }
}

/// [`compact`] com um [`JevClient`] destas opções sobre o transporte.
pub async fn compact_messages<T: Transport>(
    messages: &[Message],
    client: JevClientOptions,
    options: &CompactOptions,
    transport: T,
) -> Result<CompactResult, JevError> {
    compact(messages, &JevClient::new(client, transport), options).await
}
