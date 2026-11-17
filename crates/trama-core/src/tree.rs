//! Árvores e linhas do tempo: os arquivos de um checkout como um documento versionado.
//!
//! Uma árvore é o histórico de mudanças de um documento que se mescla sem conflito. Uma linha do
//! tempo é um ramo desse histórico, e cada checkout mostra no disco uma linha do tempo por vez.

use std::str::FromStr;

use crate::names::{self, UnknownName};
use crate::{CheckoutId, TimelineId, Timestamp, TreeId};

/// Os arquivos de um checkout como um documento versionado que se mescla sem conflito.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub id: TreeId,
    /// O checkout de onde a árvore nasceu: o do disco importado no primeiro sync, ou o do
    /// repositório git da revisão. Uma linha do tempo da árvore montada num diretório novo vira
    /// outro checkout do workspace dele.
    pub checkout_id: CheckoutId,
    /// O id completo do commit de onde a árvore nasceu, quando ela nasceu de uma revisão git: a
    /// base do diff e do blame.
    pub base_revision: Option<String>,
    /// O epoch atual: começa em 0 e sobe a cada compactação, que descarta o histórico anterior.
    pub epoch: u64,
    /// Se a árvore já trocou pacote de mudanças com outra instância; uma árvore compartilhada não
    /// compacta.
    pub shared: bool,
    pub created_at: Timestamp,
}

/// Um ramo da árvore: nasce de um fork e pode ser mesclado em outra linha do tempo da mesma árvore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    pub id: TimelineId,
    /// A árvore a que a linha do tempo pertence.
    pub tree_id: TreeId,
    /// A linha do tempo de onde esta nasceu por fork; `None` na linha do tempo principal.
    pub origin_id: Option<TimelineId>,
    /// Se a linha do tempo foi arquivada e saiu das linhas do tempo vivas.
    pub archived: bool,
    pub created_at: Timestamp,
}

/// O tipo de um arquivo da árvore.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    /// Texto UTF-8 de até 1 MiB, que se mescla por caractere.
    Text,
    /// Qualquer outro conteúdo, guardado inteiro e endereçado pelo hash.
    Binary,
    /// Um symlink, guardado pelo alvo e nunca seguido.
    Link,
}

impl FileKind {
    /// Todos os valores.
    pub const ALL: [FileKind; 3] = [FileKind::Text, FileKind::Binary, FileKind::Link];

    /// O nome, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            FileKind::Text => "text",
            FileKind::Binary => "binary",
            FileKind::Link => "link",
        }
    }
}

impl FromStr for FileKind {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "FileKind", text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_kinds_read_back_from_their_stored_names() {
        let stored: Vec<_> = FileKind::ALL.into_iter().map(FileKind::as_str).collect();
        assert_eq!(stored, ["text", "binary", "link"]);
        for kind in FileKind::ALL {
            assert_eq!(kind.as_str().parse::<FileKind>(), Ok(kind));
        }
        assert!("directory".parse::<FileKind>().is_err());
    }
}
