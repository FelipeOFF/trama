//! A importação: o que mudou no disco desde o último sync, como edições da árvore.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use trama_core::{FileId, FileKind};

use crate::disk::{self, Entry};
use crate::{ContentHash, Edit, SyncError};

/// O que o índice da montagem guarda de um arquivo: como o disco estava no último sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// O caminho relativo à raiz do checkout, separado por `/`.
    pub path: String,
    /// O arquivo da árvore que está nesse caminho.
    pub file: FileId,
    pub kind: FileKind,
    pub executable: bool,
    pub size: u64,
    /// O mtime em nanossegundos desde a época Unix.
    pub mtime: i64,
    /// O hash do conteúdo; num link, do alvo.
    pub hash: ContentHash,
}

/// O que um sync traz do disco para a árvore e para o índice.
#[derive(Debug, Clone, Default)]
pub struct Import {
    /// As edições da árvore, pela ordem dos caminhos.
    pub edits: Vec<Edit>,
    /// Os blobs dos binários lidos, pelo hash.
    pub blobs: Vec<(ContentHash, Vec<u8>)>,
    /// As entradas do índice que entram ou mudam.
    pub upserted: Vec<IndexEntry>,
    /// Os caminhos que saem do índice.
    pub removed: Vec<String>,
}

/// Compara o checkout em `root` com o índice da montagem e devolve as diferenças.
///
/// Um arquivo com o mesmo tamanho, mtime, tipo e bit de execução do índice não é lido de novo.
/// `excluded` são caminhos relativos à raiz que nunca entram na árvore, como o marcador.
pub fn import(
    root: &Path,
    excluded: &[PathBuf],
    index: &[IndexEntry],
) -> Result<Import, SyncError> {
    let mut known: BTreeMap<&str, &IndexEntry> = index
        .iter()
        .map(|entry| (entry.path.as_str(), entry))
        .collect();
    let mut import = Import::default();
    for entry in disk::walk(root, excluded)? {
        let previous = known.remove(entry.path.as_str());
        if previous.is_some_and(|previous| unchanged(previous, &entry)) {
            continue;
        }
        let read = disk::read(root, &entry)?;
        let mut written = true;
        let id = match previous {
            Some(previous) => {
                written = read.hash != previous.hash || read.content.kind() != previous.kind;
                if written {
                    import.edits.push(Edit::Write {
                        id: previous.file,
                        content: read.content.clone(),
                    });
                }
                if entry.executable != previous.executable {
                    import.edits.push(Edit::SetExecutable {
                        id: previous.file,
                        executable: entry.executable,
                    });
                }
                previous.file
            }
            None => {
                let id = FileId::new();
                import.edits.push(Edit::Create {
                    id,
                    path: entry.path.clone(),
                    executable: entry.executable,
                    content: read.content.clone(),
                });
                id
            }
        };
        import.upserted.push(index_entry(&entry, id, &read));
        if written && let Some(blob) = read.blob {
            import.blobs.push((read.hash, blob));
        }
    }
    for (path, gone) in known {
        import.edits.push(Edit::Delete { id: gone.file });
        import.removed.push(path.to_owned());
    }
    Ok(import)
}

/// Se a entrada do disco tem o que o índice registra, sem precisar ler o conteúdo.
fn unchanged(previous: &IndexEntry, entry: &Entry) -> bool {
    previous.size == entry.size
        && previous.mtime == entry.mtime
        && previous.executable == entry.executable
        && (previous.kind == FileKind::Link) == entry.link
}

fn index_entry(entry: &Entry, file: FileId, read: &disk::Read) -> IndexEntry {
    IndexEntry {
        path: entry.path.clone(),
        file,
        kind: read.content.kind(),
        executable: entry.executable,
        size: entry.size,
        mtime: entry.mtime,
        hash: read.hash,
    }
}
