//! Workspaces, repositórios e checkouts.
//!
//! Um workspace é o que a pessoa abriu no Trama: um diretório qualquer, com ou sem git e sem
//! exigir remote. Os repositórios dele são as pastas com `.git` direto nelas, e os checkouts são
//! os diretórios concretos onde as threads trabalham; um checkout pode pertencer a um repositório.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::names::{self, UnknownName};
use crate::{CheckoutId, RepositoryId, Timestamp, WorkspaceId};

/// A pasta oculta dos checkouts isolados ao lado de um workspace (K10 do grill do M5b): fica fora
/// da árvore da raiz, das buscas, da varredura das edições externas e da conta de quem divide o
/// checkout.
pub const ISOLATED_BESIDE_DIR: &str = ".trama-wt";

/// Um membro de workspace virtual, como as camadas o guardam: o apelido e a pasta real.
pub trait MemberFolder {
    /// O apelido, o primeiro trecho dos caminhos que levam ao membro.
    fn alias(&self) -> &str;
    /// A pasta real do membro.
    fn folder(&self) -> &Path;
}

/// As pastas em que uma thread trabalha (K33): a raiz do checkout ou, na raiz de um workspace
/// virtual, os membros. É o ponto único da escolha entre membros e raiz.
#[derive(Debug, Clone, Copy)]
pub enum Folders<'a, M> {
    /// Um checkout comum: a raiz.
    Root(&'a Path),
    /// A raiz de um workspace virtual: os membros, pelo apelido.
    Members(&'a [M]),
}

impl<'a, M: MemberFolder> Folders<'a, M> {
    /// Os membros, quando há algum, ou a raiz.
    pub const fn of(root: &'a Path, members: &'a [M]) -> Self {
        if members.is_empty() {
            Self::Root(root)
        } else {
            Self::Members(members)
        }
    }

    /// Se a thread trabalha nos membros de um workspace virtual.
    pub const fn is_virtual(&self) -> bool {
        matches!(self, Self::Members(_))
    }

    /// As pastas reais: a raiz ou cada membro.
    pub fn roots(&self) -> Vec<&'a Path> {
        match self {
            Self::Root(root) => vec![*root],
            Self::Members(members) => members.iter().map(MemberFolder::folder).collect(),
        }
    }
}

/// O que a pessoa abriu no Trama.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: WorkspaceId,
    /// Nome exibido; por padrão, o nome da pasta do primeiro checkout.
    pub name: String,
    pub created_at: Timestamp,
    /// A última vez que um checkout dele foi aberto.
    pub last_opened_at: Timestamp,
    /// Se o workspace é um diretório ou um workspace virtual, com membros em caminhos quaisquer.
    pub kind: WorkspaceKind,
}

/// O tipo de um workspace (K31 do grill do M5b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceKind {
    /// Um diretório aberto, com os repositórios dentro dele.
    Directory,
    /// Um workspace sem pasta própria: uma lista de membros, pastas em caminhos quaisquer, cada
    /// uma com um apelido. A raiz dele é uma pasta gerenciada pela instância.
    Virtual,
}

impl WorkspaceKind {
    /// Todos os valores.
    pub const ALL: [Self; 2] = [Self::Directory, Self::Virtual];

    /// O nome, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Directory => "directory",
            Self::Virtual => "virtual",
        }
    }
}

impl FromStr for WorkspaceKind {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "WorkspaceKind", text)
    }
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
    pub const ALL: [Self; 2] = [Self::None, Self::Git];

    /// O nome, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Git => "git",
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
    pub const ALL: [Self; 2] = [Self::Marker, Self::PathFallback];

    /// O nome, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Marker => "marker",
            Self::PathFallback => "path",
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
#[path = "workspace_tests.rs"]
mod tests;
