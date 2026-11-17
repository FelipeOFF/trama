//! Workspaces, repositórios e checkouts.
//!
//! Um workspace é o que a pessoa abriu no Trama: um diretório qualquer, com ou sem git e sem
//! exigir remote. Os repositórios dele são as pastas com `.git` direto nelas, e os checkouts são
//! os diretórios concretos onde as threads trabalham; um checkout pode pertencer a um repositório.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::names::{self, UnknownName};
use crate::{CheckoutId, RepositoryId, Timestamp, WorkspaceId};

/// O que a pessoa abriu no Trama.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: WorkspaceId,
    /// Nome exibido; por padrão, o nome da pasta do primeiro checkout.
    pub name: String,
    pub created_at: Timestamp,
    /// A última vez que um checkout dele foi aberto.
    pub last_opened_at: Timestamp,
}

/// Se o checkout é um repositório git.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vcs {
    /// Diretório sem `.git` direto nele, mesmo que fique dentro de um repositório.
    None,
    /// Diretório com `.git` direto nele, em pasta ou em arquivo (worktree git ligado).
    Git,
}

impl Vcs {
    /// Todos os valores.
    pub const ALL: [Vcs; 2] = [Vcs::None, Vcs::Git];

    /// O nome, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            Vcs::None => "none",
            Vcs::Git => "git",
        }
    }
}

impl FromStr for Vcs {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "Vcs", text)
    }
}

/// Como o Trama reconhece o checkout quando o diretório é aberto de novo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Identity {
    /// Pelo marcador local gravado na raiz do checkout.
    Marker,
    /// Pelo caminho canônico, quando o diretório não aceita escrita.
    PathFallback,
}

impl Identity {
    /// Todos os valores.
    pub const ALL: [Identity; 2] = [Identity::Marker, Identity::PathFallback];

    /// O nome, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            Identity::Marker => "marker",
            Identity::PathFallback => "path",
        }
    }
}

impl FromStr for Identity {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "Identity", text)
    }
}

/// Se o caminho registrado de um checkout ou de um repositório ainda existe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    /// O diretório está no caminho registrado.
    Available,
    /// O caminho registrado sumiu; as threads continuam visíveis, mas sem aceitar prompt.
    Unavailable,
}

/// Uma pasta do workspace que é um repositório git: tem `.git` direto nela.
///
/// Os worktrees git do repositório são checkouts dele, reconhecidos pelo git common dir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    pub id: RepositoryId,
    /// O workspace a que o repositório pertence.
    pub workspace_id: WorkspaceId,
    /// A raiz do repositório relativa à raiz do workspace; vazia quando é a própria raiz.
    pub path: PathBuf,
    /// O git common dir, compartilhado pelos worktrees git do repositório.
    pub git_common_dir: PathBuf,
    /// Quando o repositório foi registrado.
    pub created_at: Timestamp,
}

/// Um diretório concreto de um workspace onde as threads trabalham.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub id: CheckoutId,
    /// O workspace a que o checkout pertence.
    pub workspace_id: WorkspaceId,
    /// Caminho absoluto e canônico da raiz; muda quando o checkout é movido.
    pub root: PathBuf,
    /// Se o checkout é um repositório git.
    pub vcs: Vcs,
    /// O git common dir do repositório, compartilhado pelos worktrees dele.
    pub git_common_dir: Option<PathBuf>,
    /// O repositório do workspace a que o checkout pertence, se pertence a um.
    pub repository_id: Option<RepositoryId>,
    /// Como o checkout é reconhecido.
    pub identity: Identity,
    /// Quando o checkout foi registrado.
    pub created_at: Timestamp,
    /// A última vez que o checkout foi aberto.
    pub last_opened_at: Timestamp,
}

/// Um caminho que não fica dentro da raiz do checkout.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{path} não fica dentro do checkout em {root}")]
pub struct NotInCheckout {
    /// O caminho recusado.
    pub path: PathBuf,
    /// A raiz do checkout.
    pub root: PathBuf,
}

impl Checkout {
    /// O caminho relativo à raiz do checkout, que é como o Trama guarda caminhos de arquivo.
    ///
    /// Assim o checkout pode ser movido sem invalidar o que foi guardado.
    pub fn relativize(&self, path: &Path) -> Result<PathBuf, NotInCheckout> {
        path.strip_prefix(&self.root)
            .map(Path::to_path_buf)
            .map_err(|_| NotInCheckout {
                path: path.to_path_buf(),
                root: self.root.clone(),
            })
    }

    /// O caminho absoluto, na raiz atual, de um caminho guardado relativo ao checkout.
    pub fn resolve(&self, relative: &Path) -> PathBuf {
        self.root.join(relative)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout(root: &str) -> Checkout {
        Checkout {
            id: CheckoutId::new(),
            workspace_id: WorkspaceId::new(),
            root: PathBuf::from(root),
            vcs: Vcs::None,
            git_common_dir: None,
            repository_id: None,
            identity: Identity::Marker,
            created_at: Timestamp::from_millis(0),
            last_opened_at: Timestamp::from_millis(0),
        }
    }

    #[test]
    fn paths_are_kept_relative_to_the_checkout_root() {
        let checkout = checkout("/home/pessoa/projeto");
        let relative = checkout
            .relativize(Path::new("/home/pessoa/projeto/src/main.rs"))
            .unwrap();
        assert_eq!(relative, PathBuf::from("src/main.rs"));
    }

    #[test]
    fn a_relative_path_follows_the_checkout_when_it_moves() {
        let mut checkout = checkout("/home/pessoa/projeto");
        let relative = checkout
            .relativize(Path::new("/home/pessoa/projeto/README.md"))
            .unwrap();
        checkout.root = PathBuf::from("/srv/projeto");
        assert_eq!(
            checkout.resolve(&relative),
            PathBuf::from("/srv/projeto/README.md")
        );
    }

    #[test]
    fn vcs_and_identity_read_back_from_their_stored_names() {
        let stored: Vec<_> = Vcs::ALL.into_iter().map(Vcs::as_str).collect();
        assert_eq!(stored, ["none", "git"]);
        let stored: Vec<_> = Identity::ALL.into_iter().map(Identity::as_str).collect();
        assert_eq!(stored, ["marker", "path"]);
        for vcs in Vcs::ALL {
            assert_eq!(vcs.as_str().parse::<Vcs>(), Ok(vcs));
        }
        for identity in Identity::ALL {
            assert_eq!(identity.as_str().parse::<Identity>(), Ok(identity));
        }
        assert!("svn".parse::<Vcs>().is_err());
        assert!("inode".parse::<Identity>().is_err());
    }

    #[test]
    fn a_path_outside_the_checkout_is_refused() {
        let checkout = checkout("/home/pessoa/projeto");
        let error = checkout.relativize(Path::new("/etc/hosts")).unwrap_err();
        assert_eq!(error.root, PathBuf::from("/home/pessoa/projeto"));
    }
}
