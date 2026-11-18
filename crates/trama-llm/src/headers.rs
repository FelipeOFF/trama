//! Os headers extras que um provider manda em cada request, como os de um provider custom.

use std::fmt;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use trama_core::ThreadId;

/// A variável que um header usa para levar a thread do request.
pub const THREAD_ID: &str = "{thread_id}";

/// Os headers extras de um provider, já validados.
///
/// Um valor com [`THREAD_ID`] leva a thread do request no lugar da variável e não vai num request
/// sem thread.
#[derive(Clone, Default)]
pub struct Headers(Vec<(HeaderName, String)>);

impl Headers {
    pub(crate) fn push_static(&mut self, name: &'static str, value: &'static str) {
        let name = HeaderName::from_static(name);
        let _validated = HeaderValue::from_static(value);
        self.0.push((name, value.to_owned()));
    }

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

    /// Põe os headers no request da thread `thread`.
    pub(crate) fn apply(
        &self,
        http: reqwest::RequestBuilder,
        thread: Option<ThreadId>,
    ) -> Result<reqwest::RequestBuilder, InvalidHeader> {
        Ok(http.headers(self.map(thread)?))
    }

    /// Os headers de um request da thread `thread`.
    pub(crate) fn map(&self, thread: Option<ThreadId>) -> Result<HeaderMap, InvalidHeader> {
        let mut headers = HeaderMap::new();
        for (name, value) in &self.0 {
            let value = match thread {
                _ if !value.contains(THREAD_ID) => value.clone(),
                Some(thread) => value.replace(THREAD_ID, &thread.to_string()),
                None => continue,
            };
            let value = HeaderValue::from_str(&value)
                .map_err(|_| InvalidHeader::Value(name.to_string()))?;
            headers.append(name.clone(), value);
        }
        Ok(headers)
    }
}

impl fmt::Debug for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Um header extra pode levar uma credencial: o Debug mostra só os nomes.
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
            Self::Name(name) => (name, "nome"),
            Self::Value(name) => (name, "valor"),
        };
        write!(
            f,
            "o header `{name}` não é válido: o {part} tem caracteres que um header não aceita"
        )
    }
}

impl std::error::Error for InvalidHeader {}

impl From<InvalidHeader> for crate::Failure {
    fn from(error: InvalidHeader) -> Self {
        Self::new(
            trama_core::FailureCategory::InvalidRequest,
            None,
            error.to_string(),
        )
    }
}
