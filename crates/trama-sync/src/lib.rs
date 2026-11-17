//! A árvore dos arquivos de um checkout e o sync dela com o disco.
//!
//! A árvore é um documento Automerge: cada arquivo tem um id estável e guarda caminho, tipo, bit
//! de execução e conteúdo. Uma linha do tempo é um conjunto de heads sobre o histórico do
//! documento ([`Heads`]). O crate não conhece o banco: o `trama-db` guarda as mudanças, as linhas
//! do tempo, os blobs e o índice de cada montagem, e chama este crate para ler o disco ou uma
//! revisão git e editar a árvore.

mod content;
mod disk;
mod error;
mod export;
mod git;
mod import;
mod pack;
mod paths;
mod tree;

pub use content::{Blob, Content, ContentHash, TEXT_LIMIT};
pub use disk::check_writable;
pub use error::SyncError;
pub use export::{Exported, PostponeReason, Postponed, export, outdated};
pub use git::{Revision, read_revision};
pub use import::{Import, IndexEntry, import};
pub use pack::{Pack, PackError, UnsafePath};
pub use tree::{Change, Commit, CommitInfo, Edit, File, Heads, Tree};
