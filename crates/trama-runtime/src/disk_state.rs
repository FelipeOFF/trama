//! A revisão dos arquivos do checkout para o freio H15. Lê metadados sem seguir symlinks;
//! arquivos de controle do git, do jj e da instância não contam como progresso da tarefa.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use rustix::fs::FileType;

use crate::tools::path;

pub async fn snapshot(root: PathBuf) -> Option<u64> {
    tokio::task::spawn_blocking(move || scan(&root))
        .await
        .ok()
        .flatten()
}

fn scan(root: &Path) -> Option<u64> {
    let files = path::resolve(root, ".").ok()?;
    let mut pending = vec![files.root.clone()];
    let mut revision = DefaultHasher::new();
    while let Some(directory) = pending.pop() {
        for entry in files.entries(&directory).ok()? {
            if entry.path.file_name().is_some_and(|name| {
                [".git", ".jj", ".trama"].iter().any(|control| {
                    name.as_encoded_bytes()
                        .eq_ignore_ascii_case(control.as_bytes())
                })
            }) {
                continue;
            }
            entry.path.hash(&mut revision);
            entry.revision.hash(&mut revision);
            if entry.kind == FileType::Directory {
                pending.push(entry.path);
            }
        }
    }
    Some(revision.finish())
}

#[cfg(test)]
#[path = "disk_state_tests.rs"]
mod tests;
