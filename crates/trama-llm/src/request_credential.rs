//! A credencial de cada request: a chave de API ou o access token de um login, e de onde ela
//! vem.

use std::sync::Arc;

use reqwest::header::HeaderMap;

use crate::Failure;
use crate::credentials::{self, Credentials, ProviderId};
use crate::login::session::Subscription;

/// De onde vem a credencial de cada request.
#[derive(Clone)]
pub(crate) enum RequestCredential {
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
    /// O access token de um login por assinatura, renovado no emissor quando está para expirar.
    Subscription(Arc<Subscription>),
    /// Sem chave: o request vai sem credencial.
    None,
}

/// A chave de um request, com os headers que vão junto dela, como a conta de um login.
pub(crate) struct Bearer {
    pub(crate) key: String,
    pub(crate) headers: HeaderMap,
}

impl RequestCredential {
    /// A chave do request, ou `None` quando ele vai sem.
    pub(crate) async fn key(&self) -> Result<Option<String>, Failure> {
        Ok(self.bearer().await?.map(|bearer| bearer.key))
    }

    /// A chave do request com os headers dela, ou `None` quando ele vai sem.
    pub(crate) async fn bearer(&self) -> Result<Option<Bearer>, Failure> {
        let key = match self {
            RequestCredential::Key(key) => Some(key.clone()),
            RequestCredential::Credentials(credentials, provider) => {
                Some(credentials::api_key(credentials.clone(), provider.clone()).await?)
            }
            RequestCredential::Optional {
                credentials,
                provider,
                variables,
            } => {
                credentials::optional_api_key(credentials.clone(), provider.clone(), variables)
                    .await?
            }
            RequestCredential::Subscription(subscription) => {
                return subscription.bearer().await.map(Some);
            }
            RequestCredential::None => None,
        };
        Ok(key.map(|key| Bearer {
            key,
            headers: HeaderMap::new(),
        }))
    }
}
