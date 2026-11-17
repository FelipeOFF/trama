//! O conteúdo de um arquivo da árvore e o hash que endereça os blobs.

use std::fmt;

use sha2::{Digest, Sha256};
use trama_core::FileKind;

use crate::SyncError;

/// O maior texto que a árvore guarda como texto, em bytes: 1 MiB. O resto vira binário.
pub const TEXT_LIMIT: usize = 1024 * 1024;

/// O sha256 de um conteúdo: endereça os blobs e registra no índice o que o disco tinha.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    /// O hash dos bytes.
    pub fn of(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }

    /// Os 32 bytes do hash.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Lê o hash gravado; recusa tamanho diferente de 32 bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, SyncError> {
        let array: [u8; 32] = bytes.try_into().map_err(|_| {
            SyncError::Document(format!("um hash tem {} bytes, e não 32", bytes.len()))
        })?;
        Ok(Self(array))
    }
}

impl fmt::Display for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for ContentHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ContentHash({self})")
    }
}

/// Os bytes de um binário, guardados fora do documento, e o hash que os endereça.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub hash: ContentHash,
    pub bytes: Vec<u8>,
}

/// O conteúdo de um arquivo na árvore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// Texto UTF-8 de até [`TEXT_LIMIT`] bytes, que se mescla por caractere.
    Text(String),
    /// Qualquer outro conteúdo; o blob fica fora do documento, que guarda só o hash.
    Binary(ContentHash),
    /// Um symlink, pelo alvo, sem ser seguido.
    Link(String),
}

impl Content {
    /// O tipo do arquivo com este conteúdo.
    pub fn kind(&self) -> FileKind {
        match self {
            Content::Text(_) => FileKind::Text,
            Content::Binary(_) => FileKind::Binary,
            Content::Link(_) => FileKind::Link,
        }
    }

    /// O hash do blob, quando o conteúdo é binário e o blob fica fora do documento.
    pub fn blob(&self) -> Option<ContentHash> {
        match self {
            Content::Binary(hash) => Some(*hash),
            Content::Text(_) | Content::Link(_) => None,
        }
    }

    /// O hash que o índice registra deste conteúdo; num link, o do alvo.
    pub fn hash(&self) -> ContentHash {
        match self {
            Content::Text(text) => ContentHash::of(text.as_bytes()),
            Content::Binary(hash) => *hash,
            Content::Link(target) => ContentHash::of(target.as_bytes()),
        }
    }
}

/// O conteúdo lido de um arquivo, com o hash que o índice registra.
#[derive(Debug, Clone)]
pub(crate) struct Loaded {
    pub(crate) content: Content,
    pub(crate) hash: ContentHash,
    /// Os bytes, quando o conteúdo é binário e vai para um blob.
    pub(crate) blob: Option<Vec<u8>>,
}

impl Loaded {
    /// Um arquivo comum: texto UTF-8 de até [`TEXT_LIMIT`] bytes, ou binário.
    pub(crate) fn file(bytes: Vec<u8>) -> Loaded {
        let hash = ContentHash::of(&bytes);
        if bytes.len() > TEXT_LIMIT {
            return Loaded::binary(hash, bytes);
        }
        match String::from_utf8(bytes) {
            Ok(text) => Loaded {
                content: Content::Text(text),
                hash,
                blob: None,
            },
            Err(error) => Loaded::binary(hash, error.into_bytes()),
        }
    }

    /// Um symlink, pelo alvo; o hash é o do alvo.
    pub(crate) fn link(target: String) -> Loaded {
        Loaded {
            hash: ContentHash::of(target.as_bytes()),
            content: Content::Link(target),
            blob: None,
        }
    }

    fn binary(hash: ContentHash, bytes: Vec<u8>) -> Loaded {
        Loaded {
            content: Content::Binary(hash),
            hash,
            blob: Some(bytes),
        }
    }
}
