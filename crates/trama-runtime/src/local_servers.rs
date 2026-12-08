//! The local model servers (#213, L145): Ollama and LM Studio, which the Trama looks for on
//! `localhost` when the app opens, with a short deadline. The reference has only the presets.
//!
//! Before listing, the probe checks by the server's own API that it is really that server, and not
//! another service on the port: Ollama answers its version (`/api/version`) and its local models
//! (`/api/tags`); LM Studio lists its models in its own REST API (`/api/v1/models`, LM Studio
//! 0.4), with the type and the publisher of each, which an OpenAI-compatible listing does not
//! have. A confirmed server works as a provider with its preset, without a declaration.

use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use trama_llm::Model;
use trama_llm::custom::Preset;

use crate::Settings;

/// The section of the settings with the probe's deadline and the servers' ports.
pub const SECTION: &str = "local_models";

/// The key of the probe's deadline, in milliseconds.
const PROBE_TIMEOUT: &str = "probe_timeout_ms";

/// The default of `local_models.probe_timeout_ms`.
const DEFAULT_PROBE_TIMEOUT_MS: u64 = 1000;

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

    /// The base address of its Chat Completions, with the version (`…/v1`).
    pub fn base_url(&self, settings: &Settings) -> String {
        format!("{}/v1", self.origin(settings))
    }

    fn origin(&self, settings: &Settings) -> String {
        format!("http://localhost:{}", self.port(settings))
    }

    /// The conversing models of the server at its port, when its own API confirms that it is this
    /// server; `None` for another service, a closed port or a server that does not answer within
    /// `local_models.probe_timeout_ms`. LM Studio gets the `token`, when the person has one.
    pub async fn probe(&self, settings: &Settings, token: Option<String>) -> Option<Vec<Model>> {
        let origin = self.origin(settings);
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .ok()?;
        let probe = async {
            match self.api {
                Api::Ollama => ollama(&client, &origin).await,
                Api::LmStudio => lm_studio(&client, &origin, token.as_deref()).await,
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
        models
    }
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

/// The JSON of a successful `GET`, if it has the shape of `T`.
async fn get<T: DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    token: Option<&str>,
) -> Option<T> {
    let mut request = client.get(url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.bytes().await.ok()?;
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
}

/// Ollama's local models, when it answers its version and its tags.
async fn ollama(client: &reqwest::Client, origin: &str) -> Option<Vec<Model>> {
    let version: OllamaVersion = get(client, &format!("{origin}/api/version"), None).await?;
    let tags: OllamaTags = get(client, &format!("{origin}/api/tags"), None).await?;
    tracing::debug!(version = version.version, "found Ollama");
    Some(
        tags.models
            .into_iter()
            .map(|listed| {
                let mut model = Model::new(listed.model.unwrap_or_else(|| listed.name.clone()));
                model.display_name = listed.name;
                model
            })
            .filter(|model| crate::providers::chats(&model.id))
            .collect(),
    )
}

#[derive(Deserialize)]
struct LmStudioModels {
    models: Vec<LmStudioModel>,
}

#[derive(Deserialize)]
struct LmStudioModel {
    #[serde(rename = "type")]
    kind: String,
    /// LM Studio's own field, which an OpenAI-compatible listing does not have.
    publisher: String,
    key: String,
    display_name: Option<String>,
    max_context_length: Option<u64>,
}

/// LM Studio's LLMs, when its own listing has at least one model, each with its type and
/// publisher. An empty listing does not tell LM Studio from another service.
async fn lm_studio(
    client: &reqwest::Client,
    origin: &str,
    token: Option<&str>,
) -> Option<Vec<Model>> {
    let listing: LmStudioModels = get(client, &format!("{origin}/api/v1/models"), token).await?;
    if listing.models.is_empty()
        || listing
            .models
            .iter()
            .any(|model| model.publisher.is_empty())
    {
        return None;
    }
    Some(
        listing
            .models
            .into_iter()
            .filter(|listed| matches!(listed.kind.as_str(), "llm" | "vlm"))
            .map(|listed| {
                let mut model = Model::new(listed.key);
                if let Some(name) = listed.display_name {
                    model.display_name = name;
                }
                model.context_window = listed.max_context_length;
                model
            })
            .collect(),
    )
}
