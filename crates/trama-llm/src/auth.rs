//! A chave de API de cada request.

use std::sync::Arc;

use crate::Failure;
use crate::credentials::{self, Credentials, ProviderId};

/// De onde vem a chave de cada request.
#[derive(Clone)]
pub(crate) enum Auth {
    /// A chave que quem chamou passou.
    Key(String),
    /// A chave resolvida nas credenciais a cada request: a variável de ambiente do provider,
    /// senão a guardada. Sem nenhuma, o request falha como `Authentication`.
    Credentials(Arc<Credentials>, ProviderId),
    /// A chave resolvida nas credenciais a cada request, lendo `variables` no lugar das variáveis
    /// do provider. Sem nenhuma, o request vai sem chave.
    Optional {
        credentials: Arc<Credentials>,
        provider: ProviderId,
        variables: &'static [&'static str],
    },
    /// Sem chave: o request vai sem credencial.
    None,
}

impl Auth {
    /// A chave do request, ou `None` quando ele vai sem.
    pub(crate) async fn key(&self) -> Result<Option<String>, Failure> {
        match self {
            Auth::Key(key) => Ok(Some(key.clone())),
            Auth::Credentials(credentials, provider) => {
                credentials::api_key(credentials.clone(), provider.clone())
                    .await
                    .map(Some)
            }
            Auth::Optional {
                credentials,
                provider,
                variables,
            } => {
                credentials::optional_api_key(credentials.clone(), provider.clone(), variables)
                    .await
            }
            Auth::None => Ok(None),
        }
    }
}
