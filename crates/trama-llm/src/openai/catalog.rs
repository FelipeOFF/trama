//! As capacidades dos modelos da `OpenAI`, como na referência (F30): uma tabela fixa e, para os
//! outros modelos, o catálogo de modelos do backend do `ChatGPT`.
//!
//! O provider de chave busca o catálogo com a chave de API; o login do `ChatGPT` busca o mesmo
//! catálogo com o token da assinatura.

use std::time::Duration;

use reqwest::header::{ACCEPT, HeaderMap};
use serde::Deserialize;
use trama_core::FailureCategory;

use super::failure;
use crate::{Effort, Failure, Model, ThinkingMode, http};

/// A versão de cliente que o pedido do catálogo informa, como na referência.
const CLIENT_VERSION: &str = "0.999.0";

/// Quanto o pedido do catálogo espera pela resposta inteira, como na referência.
pub const TIMEOUT: Duration = Duration::from_secs(5);

/// A identidade do Trama nos requests do backend do `ChatGPT` (F20).
pub const ORIGINATOR: &str = "trama";

/// A janela de contexto de um modelo do catálogo que não informa a dele, como na referência.
const DEFAULT_CONTEXT_WINDOW: u64 = 272_000;

/// Os modelos do catálogo, em ordem de prioridade: `GET {base_url}/models` com `token`, os
/// headers do Trama e os `headers` de quem chama (a conta, no `ChatGPT`).
///
/// Ficam os modelos visíveis no seletor (`visibility: list`); com `api_only`, sai também o que o
/// catálogo marca como fora da API (`supported_in_api: false`). Sem resposta em [`TIMEOUT`],
/// falha como `Timeout`.
pub async fn fetch(
    client: &crate::http::Client,
    base_url: &str,
    token: &str,
    headers: HeaderMap,
    api_only: bool,
) -> Result<Vec<Listed>, Failure> {
    let url = format!(
        "{}/models?client_version={CLIENT_VERSION}",
        base_url.trim_end_matches('/')
    );
    let http = client
        .get(url)?
        .header(ACCEPT, "application/json")
        .header("originator", ORIGINATOR)
        .header("openai-beta", "responses=experimental")
        .headers(headers)
        .bearer_auth(token.trim());
    let listing = tokio::time::timeout(TIMEOUT, read(http)).await;
    let mut models = listing.unwrap_or_else(|_| {
        Err(Failure::new(
            FailureCategory::Timeout,
            None,
            format!(
                "o catálogo do ChatGPT não respondeu em {} s",
                TIMEOUT.as_secs()
            ),
        ))
    })?;
    models.retain(|model| {
        model.visibility == "list" && !(api_only && model.supported_in_api == Some(false))
    });
    models.sort_by_key(|model| model.priority);
    Ok(models)
}

/// Manda o pedido e lê a listagem, ou devolve a falha da resposta de erro.
async fn read(http: reqwest::RequestBuilder) -> Result<Vec<Listed>, Failure> {
    let listing: Listing =
        http::json(http, "do catálogo do ChatGPT", failure::error_response).await?;
    Ok(listing.models)
}

/// O modelo `id` com as capacidades da tabela fixa; fora dela, as do catálogo; fora dos dois,
/// sem raciocínio.
pub fn model(id: String, catalog: &[Listed]) -> Model {
    if let Some(model) = fixed(&id) {
        return model;
    }
    match catalog.iter().find(|listed| listed.slug == id) {
        Some(listed) => listed.model(),
        None => Model::new(id),
    }
}

/// Os níveis de `low` a `max`, dos gpt-5.6.
const UP_TO_MAX: &[Effort] = &[
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::XHigh,
    Effort::Max,
];

/// Os níveis de `low` a `xhigh`, dos gpt-5.5 e 5.4.
const UP_TO_XHIGH: &[Effort] = &[Effort::Low, Effort::Medium, Effort::High, Effort::XHigh];

/// Os modelos da tabela fixa, com os níveis, o esforço padrão e a janela de contexto. É também o
/// catálogo embutido da `OpenAI`, que os preços embutidos cobrem.
pub const FIXED: [FixedModel; 6] = [
    FixedModel::new("gpt-5.6-sol", UP_TO_MAX, Effort::Low, 372_000),
    FixedModel::new("gpt-5.6-terra", UP_TO_MAX, Effort::Medium, 372_000),
    FixedModel::new("gpt-5.6-luna", UP_TO_MAX, Effort::Medium, 372_000),
    FixedModel::new("gpt-5.5", UP_TO_XHIGH, Effort::Medium, 272_000),
    FixedModel::new("gpt-5.4", UP_TO_XHIGH, Effort::Medium, 272_000),
    FixedModel::new("gpt-5.4-mini", UP_TO_XHIGH, Effort::Medium, 272_000),
];

/// Um modelo da tabela fixa.
#[derive(Debug, Clone, Copy)]
pub struct FixedModel {
    pub id: &'static str,
    /// Os níveis de esforço que o modelo aceita.
    pub efforts: &'static [Effort],
    pub default_effort: Effort,
    /// A janela de contexto, em tokens.
    pub context_window: u64,
}

impl FixedModel {
    const fn new(
        id: &'static str,
        efforts: &'static [Effort],
        default_effort: Effort,
        context_window: u64,
    ) -> Self {
        Self {
            id,
            efforts,
            default_effort,
            context_window,
        }
    }
}

/// As capacidades fixas dos modelos que a referência conhece pelo id, que valem mesmo com o
/// catálogo dizendo outra coisa.
pub fn fixed(id: &str) -> Option<Model> {
    let &FixedModel {
        efforts,
        default_effort: default,
        context_window: context,
        ..
    } = FIXED.iter().find(|fixed| fixed.id == id)?;
    Some(Model {
        context_window: Some(context),
        thinking: ThinkingMode::Adaptive,
        efforts: efforts.to_vec(),
        default_effort: Some(default),
        ..Model::new(id)
    })
}

/// A listagem do catálogo.
#[derive(Debug, Deserialize)]
struct Listing {
    models: Vec<Listed>,
}

/// Um modelo do catálogo, como o backend do `ChatGPT` o descreve.
#[derive(Debug, Clone, Deserialize)]
pub struct Listed {
    /// O id do modelo, o que vai no request.
    pub(crate) slug: String,
    /// The name the selector shows, as the reference reads it (`CatalogModel::display_name`).
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    default_reasoning_level: Option<String>,
    #[serde(default)]
    supported_reasoning_levels: Vec<Level>,
    visibility: String,
    #[serde(default)]
    supported_in_api: Option<bool>,
    priority: i32,
    #[serde(default)]
    context_window: Option<u64>,
    #[serde(default)]
    max_context_window: Option<u64>,
}

/// Um nível de raciocínio que o modelo aceita.
#[derive(Debug, Clone, Deserialize)]
struct Level {
    effort: String,
}

/// Um nível de raciocínio do catálogo: `none` desliga o raciocínio; os outros são esforços.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reasoning {
    Off,
    Effort(Effort),
}

/// O nível com esse nome; um nome desconhecido não conta, como na referência.
fn reasoning(name: &str) -> Option<Reasoning> {
    let effort = match name {
        "none" => return Some(Reasoning::Off),
        "minimal" => Effort::Minimal,
        "low" => Effort::Low,
        "medium" => Effort::Medium,
        "high" => Effort::High,
        "xhigh" => Effort::XHigh,
        "max" => Effort::Max,
        _ => return None,
    };
    Some(Reasoning::Effort(effort))
}

impl Listed {
    /// The name the catalog gives the model, if any that is not blank.
    pub(crate) fn display_name(&self) -> Option<&str> {
        self.display_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }

    /// O modelo com o que o catálogo anuncia.
    ///
    /// O esforço padrão é o `default_reasoning_level`; sem ele (ou com `none`), `medium` quando
    /// o modelo aceita, senão o primeiro nível, como na referência. Um modelo sem nível de
    /// esforço fica sem raciocínio.
    pub(crate) fn model(&self) -> Model {
        let default = self.default_reasoning_level.as_deref().and_then(reasoning);
        let mut levels: Vec<Reasoning> = self
            .supported_reasoning_levels
            .iter()
            .filter_map(|level| reasoning(&level.effort))
            .collect();
        if levels.is_empty() {
            levels.extend(default);
        }
        let efforts: Vec<Effort> = levels
            .iter()
            .filter_map(|level| match level {
                Reasoning::Effort(effort) => Some(*effort),
                Reasoning::Off => None,
            })
            .collect();
        let default_effort = match default {
            Some(Reasoning::Effort(effort)) => Some(effort),
            _ if efforts.contains(&Effort::Medium) => Some(Effort::Medium),
            _ => efforts.first().copied(),
        };
        Model {
            context_window: Some(
                self.max_context_window
                    .or(self.context_window)
                    .unwrap_or(DEFAULT_CONTEXT_WINDOW),
            ),
            thinking: if default_effort.is_some() {
                ThinkingMode::Adaptive
            } else {
                ThinkingMode::None
            },
            efforts,
            default_effort,
            can_disable_thinking: levels.contains(&Reasoning::Off),
            ..Model::new(self.slug.clone())
        }
    }
}
