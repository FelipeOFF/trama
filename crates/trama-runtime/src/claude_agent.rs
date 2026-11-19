//! O Claude Agent no runtime (H02): o agente externo que roda o turno inteiro pelo ACP.
//!
//! O agente fica instalado no diretório da instância, ou é o executável de
//! `TRAMA_CLAUDE_ACP_EXECUTABLE` (G05), e sobe uma vez por runtime, com o ambiente do login shell
//! da pessoa (G06). Os [`crate::agents::Agents`] do runtime guardam o processo e as sessões.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;

use trama_acp::install::{Installation, Installer};
use trama_acp::{Agent, EXECUTABLE_ENV, Error, Failure};
use trama_core::FailureCategory;
use trama_core::external::{ConfigCategory, ConfigChoices, ConfigOption, ConfigValue};

use crate::options::EnvLookup;

/// O id do Claude Agent no modelo, `claude-agent/<modelo>`.
pub const PROVIDER: &str = "claude-agent";

/// Sobe o Claude Agent: o executável de `TRAMA_CLAUDE_ACP_EXECUTABLE` ou o instalado em
/// `installs`, instalado agora se falta, com o ambiente `environment`.
pub async fn start(
    installs: &Path,
    env: &EnvLookup,
    environment: BTreeMap<OsString, OsString>,
) -> Result<Agent, Failure> {
    let installation = match env(EXECUTABLE_ENV).filter(|path| !path.is_empty()) {
        Some(path) => Installation::from_override(OsStr::new(&path))
            .map_err(|error| Failure::new(FailureCategory::Unknown, error.to_string()))?,
        None => Installer::new(installs)
            .environment(environment.clone())
            .install()
            .await
            .map_err(|error| failure(&Error::from(error)))?,
    };
    installation
        .environment(environment)
        .start()
        .await
        .map_err(|error| failure(&error))
}

/// A config option de modelo da sessão, se o agente oferece uma (G10).
pub fn model_option(options: &[ConfigOption]) -> Option<&ConfigOption> {
    options
        .iter()
        .find(|option| option.category == Some(ConfigCategory::Model))
}

/// Se a opção de modelo tem `model` entre as escolhas.
pub fn offers(option: &ConfigOption, model: &str) -> bool {
    let ConfigValue::Select { choices, .. } = &option.value else {
        return false;
    };
    match choices {
        ConfigChoices::Ungrouped(choices) => choices.iter().any(|choice| choice.value == model),
        ConfigChoices::Grouped(groups) => groups
            .iter()
            .flat_map(|group| &group.choices)
            .any(|choice| choice.value == model),
    }
}

/// A falha do turno quando o agente não sobe ou não atende: sem login, `Authentication`, com o
/// comando que entra; o resto, `Unknown`, com a mensagem do erro (G08).
pub fn failure(error: &Error) -> Failure {
    match error {
        Error::Authentication { .. } => Failure::new(
            FailureCategory::Authentication,
            format!("{error}. Entre com `trama auth login {PROVIDER}`."),
        ),
        _ => Failure::new(FailureCategory::Unknown, error.to_string()),
    }
}
