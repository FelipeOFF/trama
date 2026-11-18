//! O modelo do turno e o provider que o responde.
//!
//! Até o registro de providers e a escolha de modelo (H17), todo turno usa um modelo fixo da
//! Anthropic, com a chave que as credenciais da instância resolvem: a variável de ambiente na
//! frente da guardada.

use std::fmt;
use std::sync::Arc;

use trama_core::ModelRef;
use trama_llm::anthropic::DEFAULT_BASE_URL;
use trama_llm::credentials::{Credentials, Keychain};
use trama_llm::{Anthropic, Provider};

use crate::Instance;
use crate::options::EnvLookup;

/// O provider do modelo padrão.
pub const DEFAULT_PROVIDER: &str = "anthropic";

/// O modelo padrão.
pub const DEFAULT_MODEL: &str = "claude-opus-5-5";

/// O limite de saída do request do modelo padrão, até o catálogo dizer o de cada modelo.
pub const MAX_OUTPUT_TOKENS: u32 = 32_000;

/// A variável que troca o endereço da API da Anthropic, como nos SDKs dela: um proxy, um gateway
/// ou o servidor local dos testes.
const ANTHROPIC_BASE_URL: &str = "ANTHROPIC_BASE_URL";

/// O modelo de um turno novo.
pub fn default_model() -> ModelRef {
    ModelRef {
        provider_id: DEFAULT_PROVIDER.to_owned(),
        model_id: DEFAULT_MODEL.to_owned(),
    }
}

/// Os providers da instância, com as credenciais dela.
pub struct Providers {
    credentials: Arc<Credentials>,
    env: EnvLookup,
}

impl fmt::Debug for Providers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Providers")
            .field("credentials", &self.credentials)
            .finish_non_exhaustive()
    }
}

impl Providers {
    /// Os providers com as credenciais guardadas no diretório da instância, cifradas com a chave
    /// do keychain, e as variáveis de `env` na frente delas.
    pub fn new(instance: &Instance, env: EnvLookup) -> Self {
        let lookup = Arc::clone(&env);
        let credentials = Credentials::new(instance.dir(), Keychain::default())
            .with_env(move |name| lookup(name));
        Self {
            credentials: Arc::new(credentials),
            env,
        }
    }

    /// O provider que responde ao modelo. Até o registro de providers, todo modelo é da
    /// Anthropic.
    pub fn for_model(&self, _model: &ModelRef) -> Arc<dyn Provider> {
        let base_url = (self.env)(ANTHROPIC_BASE_URL).filter(|url| !url.trim().is_empty());
        Arc::new(
            Anthropic::from_credentials(Arc::clone(&self.credentials))
                .with_base_url(base_url.as_deref().unwrap_or(DEFAULT_BASE_URL)),
        )
    }
}
