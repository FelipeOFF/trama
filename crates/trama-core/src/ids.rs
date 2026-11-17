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

fn checked(uuid: Uuid) -> Result<Uuid, IdError> {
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
            pub fn as_bytes(&self) -> &[u8; 16] {
                self.0.as_bytes()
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
    /// Identidade de um runner, quem executa os turnos.
    RunnerId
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_ids_are_random_v4() {
        let first = DatabaseId::new();
        let second = DatabaseId::new();
        assert_ne!(first, second);
        assert_eq!(first.as_bytes()[6] >> 4, 4, "nibble de versão");
        assert_eq!(first.as_bytes()[8] >> 6, 0b10, "variante RFC 4122");
    }

    #[test]
    fn bytes_round_trip_with_sixteen_bytes() {
        let id = DatabaseId::new();
        assert_eq!(id.as_bytes().len(), 16);
        assert_eq!(DatabaseId::from_bytes(id.as_bytes()), Ok(id));
    }

    #[test]
    fn text_is_hyphenated_lowercase_and_round_trips() {
        let id = DatabaseId::new();
        let text = id.to_string();
        assert_eq!(text.len(), 36);
        assert_eq!(text, text.to_lowercase());
        assert_eq!(text.matches('-').count(), 4);
        assert_eq!(text.parse::<DatabaseId>(), Ok(id));
    }

    #[test]
    fn wrong_length_is_refused() {
        assert_eq!(DatabaseId::from_bytes(&[0; 15]), Err(IdError::Length(15)));
        assert_eq!(DatabaseId::from_bytes(&[0; 17]), Err(IdError::Length(17)));
    }

    #[test]
    fn other_versions_are_refused() {
        let v1_like = *Uuid::new_v4().as_bytes();
        let mut bytes = v1_like;
        bytes[6] = (bytes[6] & 0x0f) | 0x10;
        assert_eq!(DatabaseId::from_bytes(&bytes), Err(IdError::Version(1)));
        assert!(matches!(
            "00000000-0000-0000-0000-000000000000".parse::<DatabaseId>(),
            Err(IdError::Version(0))
        ));
        assert!(matches!(
            "not-an-id".parse::<DatabaseId>(),
            Err(IdError::Parse(_))
        ));
    }
}
