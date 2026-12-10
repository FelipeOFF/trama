//! A credencial de cada request: a chave de API ou o access token de um login, e de onde ela
//! vem.

use std::sync::Arc;

use reqwest::header::HeaderMap;

use crate::Failure;
use crate::credentials::{self, Credentials, ProviderId};
use crate::login::session::Subscription;

/// De onde vem a credencial de cada request.
#[derive(Clone)]
pub enum RequestCredential {
    /// A chave que quem chamou passou.
    Key(String),
    /// A chave resolvida nas credenciais a cada request: a variável de ambiente do provider,
    /// senão a guardada. Sem nenhuma, o request falha como `Authentication`.
    Credentials(Arc<Credentials>, ProviderId),
    /// A chave de um provider custom, quando ela é válida para o endereço do request.
    Custom {
        credentials: Arc<Credentials>,
        id: String,
        variables: &'static [&'static str],
        allow_legacy: bool,
    },
    /// O access token de um login por assinatura, renovado no emissor quando está para expirar.
    Subscription(Arc<Subscription>),
    /// Sem chave: o request vai sem credencial.
    None,
}

/// A chave de um request, com os headers que vão junto dela, como a conta de um login.
pub struct Bearer {
    pub(crate) key: String,
    pub(crate) headers: HeaderMap,
}

impl RequestCredential {
    /// A chave do request, ou `None` quando ele vai sem.
    pub(crate) async fn key(&self, endpoint: &str) -> Result<Option<String>, Failure> {
        Ok(self.bearer(endpoint).await?.map(|bearer| bearer.key))
    }

    /// A chave do request com os headers dela, ou `None` quando ele vai sem.
    pub(crate) async fn bearer(&self, endpoint: &str) -> Result<Option<Bearer>, Failure> {
        let key = match self {
            Self::Key(key) => Some(key.clone()),
            Self::Credentials(credentials, provider) => {
                Some(credentials::api_key(credentials.clone(), provider.clone()).await?)
            }
            Self::Custom {
                credentials,
                id,
                variables,
                allow_legacy,
            } => {
                let credentials = credentials.clone();
                let (id, endpoint, variables, allow_legacy) =
                    (id.clone(), endpoint.to_owned(), *variables, *allow_legacy);
                credentials::request_api_key(ProviderId::Custom(id.clone()), move |_| {
                    credentials.resolve_custom(&id, &endpoint, variables, allow_legacy)
                })
                .await?
            }
            Self::Subscription(subscription) => {
                return subscription.bearer().await.map(Some);
            }
            Self::None => None,
        };
        Ok(key.map(|key| Bearer {
            key,
            headers: HeaderMap::new(),
        }))
    }
}
