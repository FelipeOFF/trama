//! The local model servers (#213, L145): Ollama and LM Studio, which the Trama looks for on
//! `localhost` when the app opens, with a short deadline. The reference has only the presets.
//!
//! Before listing, the probe checks by the server's own API that it is really that server, and not
//! another service on the port: Ollama answers its version (`/api/version`) and its local models
//! (`/api/tags`); LM Studio lists its models in its own REST API (`/api/v1/models`, LM Studio
//! 0.4), with the type and the publisher of each, which an OpenAI-compatible listing does not
//! have. A confirmed server works as a provider with its preset, without a declaration.

use std::{sync::Arc, time::Duration};

use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use trama_llm::Model;
use trama_llm::credentials::{Credential, Credentials};
use trama_llm::custom::Preset;

use crate::Settings;

/// What the latest completed probe of a local model server found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalServerStatus {
    NotProbed,
    Responding,
    NoResponse,
    DiscoverySkipped,
}

/// A server row in Agent Connections (#213, L191).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct LocalServerState {
    pub id: &'static str,
    pub name: &'static str,
    pub status: LocalServerStatus,
}

/// The section of the settings with the probe's deadline and the servers' ports.
pub const SECTION: &str = "local_models";

/// The key of the probe's deadline, in milliseconds.
const PROBE_TIMEOUT: &str = "probe_timeout_ms";

/// The default of `local_models.probe_timeout_ms`.
const DEFAULT_PROBE_TIMEOUT_MS: u64 = 1000;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const OLLAMA_SHOW_CONCURRENCY: usize = 8;

/// Which server's API confirms it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Api {
    Ollama,
    LmStudio,
}

/// A local model server the Trama looks for.
#[derive(Debug)]
pub struct LocalServer {
    /// The provider's id, as in `ollama/<model>`.
    pub id: &'static str,
    /// The preset that talks to it.
    pub preset: Preset,
    /// The key of its port in [`SECTION`].
    port_key: &'static str,
    default_port: u16,
    api: Api,
}

/// The local servers, in the selector's order.
pub const SERVERS: [LocalServer; 2] = [
    LocalServer {
        id: "ollama",
        preset: Preset::Ollama,
        port_key: "ollama_port",
        default_port: 11434,
        api: Api::Ollama,
    },
    LocalServer {
        id: "lm-studio",
        preset: Preset::LmStudio,
        port_key: "lm_studio_port",
        default_port: 1234,
        api: Api::LmStudio,
    },
];

/// The local server with this provider id.
pub fn server(id: &str) -> Option<&'static LocalServer> {
    SERVERS.iter().find(|server| server.id == id)
}

impl LocalServer {
    /// Its port: `local_models.<server>_port`, or the server's default.
    pub fn port(&self, settings: &Settings) -> u16 {
        settings
            .get_at::<u16>(&[SECTION, self.port_key])
            .ok()
            .flatten()
            .unwrap_or(self.default_port)
    }

    /// The conversing models of the server at its port, when its own API confirms that it is this
    /// server; `None` for another service, a closed port or a server that does not answer within
    /// `local_models.probe_timeout_ms`, including the lookup of any LM Studio token.
    pub async fn probe(
        &self,
        port: u16,
        settings: &Settings,
        credentials: Arc<Credentials>,
    ) -> Option<Arc<[Model]>> {
        let origin = format!("http://localhost:{port}");
        let probe = async {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .ok()?;
            match self.api {
                Api::Ollama => ollama(&client, &origin).await,
                Api::LmStudio => lm_studio(&client, &origin, credentials).await,
            }
        };
        let models = tokio::time::timeout(probe_timeout(settings), probe)
            .await
            .ok()
            .flatten();
        tracing::debug!(
            server = self.id,
            %origin,
            confirmed = models.is_some(),
            "probed a local model server"
        );
        models.map(Arc::from)
    }
}

async fn lm_studio_token(credentials: Arc<Credentials>, origin: &str) -> Option<String> {
    let endpoint = format!("{origin}/v1");
    tokio::task::spawn_blocking(move || {
        let resolved = credentials
            .resolve_custom("lm-studio", &endpoint, Preset::LmStudio.variables(), true)
            .ok()??;
        let Credential::ApiKey { key } = resolved.credential else {
            return None;
        };
        Some(key)
    })
    .await
    .ok()
    .flatten()
}

/// `local_models.probe_timeout_ms`, one second without it.
fn probe_timeout(settings: &Settings) -> Duration {
    let millis = settings
        .get_at::<u64>(&[SECTION, PROBE_TIMEOUT])
        .ok()
        .flatten()
        .unwrap_or(DEFAULT_PROBE_TIMEOUT_MS);
    Duration::from_millis(millis)
}

/// The JSON of a successful response with a bounded body, including chunked responses.
async fn json<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Option<T> {
    read_json(request.send().await.ok()?).await
}

async fn read_json<T: DeserializeOwned>(mut response: reqwest::Response) -> Option<T> {
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_RESPONSE_BYTES - body.len() {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok()
}

#[derive(Deserialize)]
struct OllamaVersion {
    version: String,
}

#[derive(Deserialize)]
struct OllamaTags {
    models: Vec<OllamaModel>,
}

#[derive(Deserialize)]
struct OllamaModel {
    name: String,
    model: Option<String>,
    digest: String,
}

#[derive(Deserialize)]
struct OllamaDetails {
    capabilities: Vec<String>,
}

/// Ollama's local models, when it answers its version and its tags.
async fn ollama(client: &reqwest::Client, origin: &str) -> Option<Vec<Model>> {
    let version: OllamaVersion = json(client.get(format!("{origin}/api/version"))).await?;
    if version.version.trim().is_empty() {
        return None;
    }
    let tags: OllamaTags = json(client.get(format!("{origin}/api/tags"))).await?;
    Some(
        stream::iter(tags.models)
            .map(|listed| ollama_chat(client, origin, listed))
            .buffered(OLLAMA_SHOW_CONCURRENCY)
            .filter_map(std::future::ready)
            .collect()
            .await,
    )
}

async fn ollama_chat(client: &reqwest::Client, origin: &str, listed: OllamaModel) -> Option<Model> {
    let id = listed.model.unwrap_or_else(|| listed.name.clone());
    if id.trim().is_empty() || listed.digest.trim().is_empty() {
        return None;
    }
    let details: OllamaDetails = json(
        client
            .post(format!("{origin}/api/show"))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(serde_json::json!({"model": id}).to_string()),
    )
    .await?;
    if !details
        .capabilities
        .iter()
        .any(|capability| capability == "completion")
    {
        return None;
    }
    let mut model = Model::new(id);
    model.display_name = listed.name;
    Some(model)
}

#[derive(Deserialize)]
struct LmStudioModels {
    models: Vec<LmStudioModel>,
}

#[derive(Deserialize)]
struct LegacyLmStudioModels {
    data: Vec<LmStudioModel>,
}

#[derive(Deserialize)]
struct LmStudioModel {
    #[serde(rename = "type")]
    kind: String,
    /// LM Studio's own field, which an OpenAI-compatible listing does not have.
    publisher: String,
    #[serde(alias = "id")]
    key: String,
    display_name: Option<String>,
    max_context_length: Option<u64>,
    #[serde(default)]
    loaded_instances: Vec<LmStudioInstance>,
}

#[derive(Deserialize)]
struct LmStudioInstance {
    id: String,
    config: LmStudioInstanceConfig,
}

#[derive(Deserialize)]
struct LmStudioInstanceConfig {
    context_length: u64,
}

impl LmStudioModel {
    fn chat_models(self) -> Vec<Model> {
        let name = self.display_name.unwrap_or_else(|| self.key.clone());
        if self.loaded_instances.is_empty() {
            let mut model = Model::new(self.key);
            model.display_name = name;
            model.context_window = self.max_context_length;
            return vec![model];
        }
        self.loaded_instances
            .into_iter()
            .map(|loaded| {
                let mut model = Model::new(loaded.id);
                model.display_name = if model.id == self.key {
                    name.clone()
                } else {
                    format!("{name} ({})", model.id)
                };
                model.context_window = Some(loaded.config.context_length);
                model
            })
            .collect()
    }
}

/// LM Studio's response from its own listing, with a type and publisher for each model.
async fn lm_studio(
    client: &reqwest::Client,
    origin: &str,
    credentials: Arc<Credentials>,
) -> Option<Vec<Model>> {
    let request = || client.get(format!("{origin}/api/v1/models"));
    let mut response = request().send().await.ok()?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        let token = lm_studio_token(credentials, origin).await?;
        response = request().bearer_auth(token).send().await.ok()?;
    }
    let models = if response.status() == reqwest::StatusCode::NOT_FOUND {
        let legacy: LegacyLmStudioModels =
            json(client.get(format!("{origin}/api/v0/models"))).await?;
        legacy.data
    } else {
        read_json::<LmStudioModels>(response).await?.models
    };
    if models
        .iter()
        .any(|model| model.publisher.trim().is_empty() || model.key.trim().is_empty())
    {
        return None;
    }
    Some(
        models
            .into_iter()
            .filter(|listed| matches!(listed.kind.as_str(), "llm" | "vlm"))
            .flat_map(LmStudioModel::chat_models)
            .collect(),
    )
}
