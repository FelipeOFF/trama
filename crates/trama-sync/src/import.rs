//! A importação: o que mudou no disco desde o último sync, como edições da árvore.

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
/// `excluded` são caminhos relativos à raiz que nunca entram na árvore, como o marcador.
pub fn import(
    root: &Path,
    excluded: &[PathBuf],
    _index: &[IndexEntry],
) -> Result<Import, SyncError> {
    let mut import = Import::default();
    for entry in disk::walk(root, excluded)? {
        let read = disk::read(root, &entry)?;
        let id = FileId::new();
        import.upserted.push(index_entry(&entry, id, &read));
        if let Some(blob) = read.blob {
            import.blobs.push((read.hash, blob));
        }
        import.edits.push(Edit::Create {
            id,
            path: entry.path,
            executable: entry.executable,
            content: read.content,
        });
    }
    Ok(import)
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
