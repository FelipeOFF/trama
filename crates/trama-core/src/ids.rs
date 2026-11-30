//! Ids do Trama: UUID v4 aleatórios, guardados como BLOB de 16 bytes.
//!
//! Em texto, um id sai hifenizado e em minúsculas. Ao ler bytes ou texto, só um UUID v4 é aceito.

use std::fmt;
use std::str::FromStr;

use uuid::Uuid;

/// Por que bytes ou texto não formam um id do Trama.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    /// O id gravado não tem os 16 bytes de um UUID.
    #[error("o id tem {0} bytes, e não os 16 de um UUID")]
    Length(usize),
    /// O UUID não é da versão 4.
    #[error("o id é um UUID da versão {0}, e não da versão 4")]
    Version(usize),
    /// O texto não é um UUID.
    #[error("o texto não é um UUID: {0}")]
    Parse(String),
}

const fn checked(uuid: Uuid) -> Result<Uuid, IdError> {
    match uuid.get_version_num() {
        4 => Ok(uuid),
        other => Err(IdError::Version(other)),
    }
}

macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Uuid);

        impl $name {
            /// Gera um id novo, UUID v4 aleatório.
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }

            /// Os 16 bytes que vão para a coluna BLOB.
            pub const fn as_bytes(&self) -> &[u8; 16] {
                self.0.as_bytes()
            }

            /// Os 8 primeiros caracteres do id, como a pessoa e o agente veem o que não tem nome.
            pub fn short(&self) -> String {
                let mut text = self.to_string();
                text.truncate(8);
                text
            }

            /// Lê o id de uma coluna BLOB; recusa tamanho diferente de 16 e UUID que não seja v4.
            pub fn from_bytes(bytes: &[u8]) -> Result<Self, IdError> {
                let array: [u8; 16] = bytes.try_into().map_err(|_| IdError::Length(bytes.len()))?;
                checked(Uuid::from_bytes(array)).map(Self)
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0.hyphenated(), f)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
                text.parse().map_err(serde::de::Error::custom)
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                let uuid = Uuid::parse_str(text).map_err(|error| IdError::Parse(error.to_string()))?;
                checked(uuid).map(Self)
            }
        }
    };
}

define_id!(
    /// Identidade do banco local, gravada uma vez quando o banco é criado.
    DatabaseId
);

define_id!(
    /// Identidade de um workspace: o que a pessoa abriu no Trama.
    WorkspaceId
);

define_id!(
    /// Identidade de um checkout: um diretório concreto de um workspace.
    CheckoutId
);

define_id!(
    /// Identidade de um repositório: uma pasta do workspace com `.git` direto nela.
    RepositoryId
);

define_id!(
    /// Identidade de uma thread.
    ThreadId
);

define_id!(
    /// Identidade de um turno.
    TurnId
);

define_id!(
    /// Identidade de uma mensagem do transcript.
    MessageId
);

define_id!(
    /// A comment chain on an excerpt of the transcript.
    CommentId
);

define_id!(
    /// Identidade de um marcador de compactação da thread.
    CompactionId
);

define_id!(
    /// Identidade de um runner, quem executa os turnos.
    RunnerId
);

define_id!(
    /// Identidade de quem reserva um turno para executá-lo: cada runtime aberto tem a sua (H10).
    LeaseOwnerId
);

define_id!(
    /// Identidade de uma mensagem na fila da thread.
    QueuedId
);

define_id!(
    /// Identidade de uma árvore: os arquivos de um checkout como um documento versionado.
    TreeId
);

define_id!(
    /// Identidade de uma linha do tempo: um ramo da árvore.
    TimelineId
);

define_id!(
    /// Identidade de um arquivo da árvore, que fica a mesma quando o arquivo é renomeado.
    FileId
);

define_id!(
    /// The identity of a tag of the instance (#145).
    TagId
);

define_id!(
    /// The identity of a Destaque of a thread (#149).
    HighlightId
);

#[cfg(test)]
#[path = "ids_tests.rs"]
mod tests;
