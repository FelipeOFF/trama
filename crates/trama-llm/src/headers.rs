//! Os headers extras que um provider manda em cada request, como os de um provider custom.

use std::fmt;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use trama_core::ThreadId;

/// A variável que um header usa para levar a thread do request.
pub(crate) const THREAD_ID: &str = "{thread_id}";

/// Os headers extras de um provider, já validados.
///
/// Um valor com [`THREAD_ID`] leva a thread do request no lugar da variável e não vai num request
/// sem thread.
#[derive(Clone, Default)]
pub(crate) struct Headers(Vec<(HeaderName, String)>);

impl Headers {
    /// Acrescenta um header, ou recusa o nome ou o valor que um header não aceita.
    pub(crate) fn push(&mut self, name: &str, value: &str) -> Result<(), InvalidHeader> {
        let header = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| InvalidHeader::Name(name.into()))?;
        // A thread entra como um UUID, que um header sempre aceita.
        let sample = value.replace(THREAD_ID, &ThreadId::new().to_string());
        HeaderValue::from_str(&sample).map_err(|_| InvalidHeader::Value(name.into()))?;
        self.0.push((header, value.to_owned()));
        Ok(())
    }

    /// Põe os headers no request da thread `session`.
    pub(crate) fn apply(
        &self,
        http: reqwest::RequestBuilder,
        session: Option<ThreadId>,
    ) -> reqwest::RequestBuilder {
        http.headers(self.map(session))
    }

    /// Os headers de um request da thread `session`.
    pub(crate) fn map(&self, session: Option<ThreadId>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in &self.0 {
            let value = match session {
                _ if !value.contains(THREAD_ID) => value.clone(),
                Some(thread) => value.replace(THREAD_ID, &thread.to_string()),
                None => continue,
            };
            let value = HeaderValue::from_str(&value).expect("o valor foi validado no push");
            headers.append(name.clone(), value);
        }
        headers
    }
}

impl fmt::Debug for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Um header extra pode levar um segredo: o Debug mostra só os nomes.
        f.debug_list()
            .entries(self.0.iter().map(|(name, _)| name))
            .finish()
    }
}

/// Um header extra que um request HTTP não aceita, pelo nome dele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidHeader {
    /// O nome tem caracteres que um header não aceita.
    Name(String),
    /// O valor tem caracteres que um header não aceita.
    Value(String),
}

impl fmt::Display for InvalidHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, part) = match self {
            InvalidHeader::Name(name) => (name, "nome"),
            InvalidHeader::Value(name) => (name, "valor"),
        };
        write!(
            f,
            "o header `{name}` não é válido: o {part} tem caracteres que um header não aceita"
        )
    }
}

impl std::error::Error for InvalidHeader {}
