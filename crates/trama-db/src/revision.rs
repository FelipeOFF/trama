//! A árvore a partir de uma revisão git: começa a linha do tempo de um commit conhecido.

use std::path::Path;

use trama_core::{Availability, CheckoutId, Timeline};
use trama_sync::{CommitInfo, Tree};

use crate::sync::checkout_root;
use crate::workspaces::availability_of;
use crate::{Db, DbError, git, marker, trees};

impl Db {
    /// Cria uma árvore com os arquivos da revisão `revision` do repositório git do checkout.
    ///
    /// Os arquivos saem do commit pelo `git` CLI, sem checkout: o disco do checkout não muda nem
    /// entra na árvore. Devolve a linha do tempo principal da árvore nova. Uma revisão que não
    /// existe devolve [`DbError::RevisionNotFound`], sem gravar nada.
    pub fn tree_from_git_revision(
        &mut self,
        checkout: CheckoutId,
        revision: &str,
    ) -> Result<Timeline, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            if availability_of(tx, checkout)? == Availability::Unavailable {
                return Err(DbError::CheckoutUnavailable {
                    checkout: checkout.to_string(),
                });
            }
            let root = checkout_root(tx, checkout)?;
            let git_dir =
                git::git_dir(Path::new(&root)).ok_or_else(|| DbError::NotARepository {
                    checkout: checkout.to_string(),
                })?;
            let read = trama_sync::read_revision(&git_dir, revision, &marker::local_paths())?
                .ok_or_else(|| DbError::RevisionNotFound {
                    revision: revision.to_owned(),
                })?;
            let info = |message| CommitInfo { message, time: now };
            let (mut tree, created) = Tree::create(trees::actor(tx)?, info("create tree"))?;
            let origin = trees::Origin {
                checkout,
                base_revision: Some(&read.commit),
            };
            let timeline = trees::insert_tree(tx, origin, &created.change, &created.heads, now)?;
            let message = format!("import from git {}", read.commit);
            if let Some(commit) = tree.apply(&created.heads, &read.edits, info(&message))? {
                trees::insert_changes(tx, timeline.tree_id, std::slice::from_ref(&commit.change))?;
                trees::set_heads(tx, timeline.id, &commit.heads)?;
            }
            trees::insert_blobs(tx, timeline.tree_id, &read.blobs)?;
            Ok(timeline)
        })
    }
}
