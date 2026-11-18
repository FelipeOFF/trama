//! O modelo do turno (H17): qual modelo responde e o que o catálogo do provider diz dele.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use serde::{Deserialize, Deserializer};
use trama_core::ModelRef;
use trama_llm::{Effort, Failure, Model, Provider, Thinking};

use crate::providers::{self, Providers};
use crate::{RuntimeError, Settings};

/// O provider do modelo padrão quando nenhum provider tem credencial.
pub const DEFAULT_PROVIDER: &str = "anthropic";

/// O modelo padrão da Anthropic, o de quando nenhum provider tem credencial.
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

/// O limite de saída do request quando o catálogo não informa o do modelo.
const FALLBACK_MAX_OUTPUT_TOKENS: u32 = 32_000;

/// Um modelo de um provider, com o esforço de raciocínio pedido: `provider/model-id[effort=LEVEL]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSpec {
    /// O id do provider, como `anthropic`.
    pub provider: String,
    /// O id do modelo no provider.
    pub model: String,
    /// O esforço de raciocínio pedido; sem ele, vale o padrão do modelo.
    pub effort: Option<Effort>,
}

impl ModelSpec {
    /// O modelo `model` do `provider`, sem esforço.
    pub fn new(provider: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            effort: None,
        }
    }

    /// O modelo como o turno o grava.
    pub fn model_ref(&self) -> ModelRef {
        ModelRef {
            provider_id: self.provider.clone(),
            model_id: self.model.clone(),
        }
    }
}

/// Os níveis de esforço, pelo nome com que a pessoa os escreve.
const EFFORTS: [Effort; 6] = [
    Effort::Minimal,
    Effort::Low,
    Effort::Medium,
    Effort::High,
    Effort::XHigh,
    Effort::Max,
];

impl FromStr for ModelSpec {
    type Err = ModelSpecError;

    /// Lê `provider/model-id`, com `[effort=LEVEL]` no fim quando há esforço. O id do modelo vai
    /// até o fim ou até o `[` da opção e pode ter `/`, como os do `OpenRouter`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let malformed = || ModelSpecError::Malformed(text.to_owned());
        let (name, effort) = match text.strip_suffix(']') {
            Some(rest) => {
                let (name, option) = rest.rsplit_once('[').ok_or_else(malformed)?;
                (name, Some(effort(option)?))
            }
            None => (text, None),
        };
        let (provider, model) = name.split_once('/').ok_or_else(malformed)?;
        let invalid =
            |part: &str| part.is_empty() || part.contains(['[', ']']) || part.trim() != part;
        if invalid(provider) || invalid(model) {
            return Err(malformed());
        }
        Ok(Self {
            effort,
            ..Self::new(provider, model)
        })
    }
}

/// O esforço da opção `effort=LEVEL`.
fn effort(option: &str) -> Result<Effort, ModelSpecError> {
    let Some(level) = option.strip_prefix("effort=") else {
        return Err(ModelSpecError::Option(option.to_owned()));
    };
    EFFORTS
        .into_iter()
        .find(|effort| effort.as_str() == level)
        .ok_or_else(|| ModelSpecError::Effort(level.to_owned()))
}

impl fmt::Display for ModelSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.provider, self.model)?;
        match self.effort {
            Some(effort) => write!(f, "[effort={}]", effort.as_str()),
            None => Ok(()),
        }
    }
}

/// Por que um texto não é um modelo.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelSpecError {
    /// O texto não tem a forma `provider/model-id[effort=LEVEL]`.
    #[error("`{0}` não é um modelo: use provider/model-id ou provider/model-id[effort=LEVEL]")]
    Malformed(String),
    /// A opção entre colchetes não é `effort`.
    #[error("a opção `{0}` não existe: o modelo só aceita [effort=LEVEL]")]
    Option(String),
    /// O nível de esforço não existe.
    #[error("o esforço `{0}` não existe: use minimal, low, medium, high, xhigh ou max")]
    Effort(String),
}

impl<'de> Deserialize<'de> for ModelSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// A setting do modelo padrão das threads novas, no formato de [`ModelSpec`].
pub const MODEL_SETTING: &str = "model";

/// De onde veio o modelo de um turno, na ordem em que a escolha procura (H17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModelSource {
    /// O modelo pedido para o turno, como o `--model` do CLI.
    Prompt,
    /// O modelo do último turno da thread.
    Thread,
    /// A setting [`MODEL_SETTING`].
    Settings,
    /// O padrão fixo do primeiro provider com credencial.
    Default,
}

/// O modelo escolhido para um turno e de onde ele veio.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChosenModel {
    pub spec: ModelSpec,
    pub source: ModelSource,
}

/// Escolhe o modelo do turno (H17): o pedido, senão o do último turno da thread, senão o das
/// settings, senão o padrão do primeiro provider com credencial.
///
/// O esforço vem com o modelo pedido ou com o das settings; o modelo da thread usa o esforço
/// das settings quando elas apontam o mesmo modelo, e o padrão também. Um provider que não existe
/// é recusado.
pub async fn choose(
    providers: &Providers,
    settings: &Settings,
    thread: Option<ModelRef>,
    requested: Option<ModelSpec>,
) -> Result<ChosenModel, RuntimeError> {
    let configured: Option<ModelSpec> = settings.get(MODEL_SETTING)?;
    let (spec, source) = match (requested, thread, configured) {
        (Some(spec), _, _) => (spec, ModelSource::Prompt),
        (None, Some(model), configured) => {
            let effort = configured
                .filter(|spec| spec.model_ref() == model)
                .and_then(|spec| spec.effort);
            let spec = ModelSpec {
                effort,
                ..ModelSpec::new(model.provider_id, model.model_id)
            };
            (spec, ModelSource::Thread)
        }
        (None, None, Some(spec)) => (spec, ModelSource::Settings),
        (None, None, None) => (providers.default_model().await, ModelSource::Default),
    };
    if spec.provider != crate::claude_agent::PROVIDER
        && !providers::exists(&spec.provider, settings)
    {
        return Err(RuntimeError::UnknownProvider {
            provider: spec.provider,
        });
    }
    Ok(ChosenModel { spec, source })
}

/// O modelo pronto para o turno: o provider que responde, o modelo como o catálogo o descreve e o
/// esforço pedido.
#[derive(Clone)]
pub struct TurnModel {
    pub provider: Arc<dyn Provider>,
    pub model: Model,
    pub effort: Option<Effort>,
}

impl fmt::Debug for TurnModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnModel")
            .field("model", &self.model)
            .field("effort", &self.effort)
            .finish_non_exhaustive()
    }
}

impl TurnModel {
    /// O limite de saída do request: o máximo do modelo no catálogo.
    pub fn max_output_tokens(&self) -> u32 {
        self.model
            .max_output_tokens
            .unwrap_or(FALLBACK_MAX_OUTPUT_TOKENS)
    }

    /// O raciocínio que o request pede, pelo modo do modelo e pelo esforço.
    pub fn thinking(&self) -> Thinking {
        self.model.thinking_with(self.effort)
    }
}

/// Prepara o modelo do turno: monta o provider e procura o modelo no catálogo dele.
///
/// Um catálogo que falha, como sem credencial, não impede o turno: ele termina com a falha.
pub async fn prepare(
    providers: &Providers,
    settings: &Settings,
    spec: &ModelSpec,
) -> Result<Result<TurnModel, Failure>, RuntimeError> {
    let provider = providers.build(&spec.provider, settings)?;
    let models = match provider.models().await {
        Ok(models) => models,
        Err(failure) => return Ok(Err(failure)),
    };
    let model = models
        .into_iter()
        .find(|model| model.id == spec.model)
        .ok_or_else(|| RuntimeError::UnknownModel {
            provider: spec.provider.clone(),
            model: spec.model.clone(),
        })?;
    Ok(Ok(TurnModel {
        provider,
        model,
        effort: spec.effort,
    }))
}
