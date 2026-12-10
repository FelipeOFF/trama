//! O modelo do turno (H17) e o esforço que a thread guarda por modelo (L190).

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
            effort: self.effort,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
enum SavedEffort {
    #[default]
    Unrecorded,
    Default,
    Level(Effort),
}

/// O esforço guardado e o da setting quando ela nomeia o mesmo modelo.
#[derive(Debug, Clone, Copy, Default)]
pub struct EffortPreference {
    remembered: SavedEffort,
    configured: Option<Effort>,
}

impl EffortPreference {
    pub fn for_model(
        preferences: &trama_db::ModelPreferences,
        spec: &ModelSpec,
        configured: Option<&ModelSpec>,
    ) -> Self {
        Self {
            remembered: preferences.for_model(&spec.provider, &spec.model).map_or(
                SavedEffort::Unrecorded,
                |model| {
                    model
                        .effort
                        .map_or(SavedEffort::Default, SavedEffort::Level)
                },
            ),
            configured: configured
                .filter(|model| model.provider == spec.provider && model.model == spec.model)
                .and_then(|model| model.effort),
        }
    }

    pub fn resolve(self, inherited: Option<Effort>, levels: &[Effort]) -> Option<Effort> {
        let effort = match self.remembered {
            SavedEffort::Unrecorded => inherited,
            SavedEffort::Default => None,
            SavedEffort::Level(level) => Some(level).filter(|level| levels.contains(level)),
        };
        effort.or(self.configured)
    }
}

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
    level
        .parse()
        .map_err(|_| ModelSpecError::Effort(level.to_owned()))
}

impl serde::Serialize for ModelSpec {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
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
    /// O padrão do catálogo do primeiro provider com credencial, ou o da tabela local quando o
    /// catálogo falha ou vem vazio (H51).
    Default,
}

/// O modelo escolhido para um turno e de onde ele veio.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChosenModel {
    pub spec: ModelSpec,
    pub source: ModelSource,
    /// O modelo como o catálogo o descreve, quando a escolha já leu o catálogo para achar o
    /// padrão (ou viu que ele não tem modelo que converse): o turno não o lê de novo.
    pub(crate) listed: Option<Model>,
}

/// Escolhe o modelo do turno (H17): o pedido, senão o do último turno da thread, senão o das
/// settings, senão o padrão do catálogo do primeiro provider com credencial (H51).
///
/// O esforço acompanha o modelo escolhido. Uma camada de menor prioridade só é lida quando
/// nenhuma das anteriores escolheu o modelo. Um provider que não existe, nem como agente
/// declarado nas settings, é recusado.
pub async fn choose(
    providers: &Providers,
    settings: &Settings,
    thread: Option<ModelRef>,
    requested: Option<ModelSpec>,
) -> Result<ChosenModel, RuntimeError> {
    let (spec, source, listed) = match (requested, thread) {
        (Some(spec), _) => (spec, ModelSource::Prompt, None),
        (None, Some(model)) => {
            let spec = ModelSpec {
                effort: model.effort,
                ..ModelSpec::new(model.provider_id, model.model_id)
            };
            (spec, ModelSource::Thread, None)
        }
        (None, None) => {
            if let Some(spec) = settings.get(MODEL_SETTING)? {
                (spec, ModelSource::Settings, None)
            } else {
                let default = providers.default_model(settings).await?;
                (default.spec, ModelSource::Default, default.listed)
            }
        }
    };
    providers::check_agent_id(&spec.provider, settings)?;
    if !providers::exists(&spec.provider, settings)
        && !crate::agents::external(settings, &spec.provider)?
        && !providers.confirm_local(&spec.provider, settings).await
    {
        return Err(RuntimeError::UnknownProvider {
            provider: spec.provider,
        });
    }
    Ok(ChosenModel {
        spec,
        source,
        listed,
    })
}

/// O modelo pronto para o turno: o provider que responde, o modelo como o catálogo o descreve e o
/// esforço pedido.
#[derive(Clone)]
pub struct TurnModel {
    /// O id do provider, como `anthropic`.
    pub provider_id: Arc<str>,
    pub provider: Arc<dyn Provider>,
    pub model: Model,
    pub effort: Option<Effort>,
}

impl fmt::Debug for TurnModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnModel")
            .field("provider_id", &self.provider_id)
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

/// Prepara o modelo do turno: monta o provider e procura o modelo no catálogo dele, ou usa o
/// `listed` que a escolha já achou no catálogo.
///
/// Um catálogo que falha, como sem credencial, não impede o turno: ele termina com a falha.
pub async fn prepare(
    providers: &Providers,
    settings: &Settings,
    spec: &ModelSpec,
    listed: Option<Model>,
) -> Result<Result<TurnModel, Failure>, RuntimeError> {
    let (provider, local_models) = providers.build_with_local_catalog(&spec.provider, settings)?;
    let lookup = |model: &Model| model.id == spec.model;
    let model = match (local_models, listed) {
        (Some(models), _) => models.iter().find(|model| lookup(model)).cloned(),
        (None, Some(model)) if lookup(&model) => Some(model),
        _ => match provider.models().await {
            Ok(models) => models.into_iter().find(lookup),
            Err(failure) => return Ok(Err(failure)),
        },
    }
    .or_else(|| crate::model_catalog::additional_model(settings, spec))
    .ok_or_else(|| RuntimeError::UnknownModel {
        provider: spec.provider.clone(),
        model: spec.model.clone(),
    })?;
    Ok(Ok(TurnModel {
        provider_id: Arc::from(spec.provider.as_str()),
        provider,
        model,
        effort: spec.effort,
    }))
}
