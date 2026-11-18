//! A importação: o que mudou no disco desde o último sync, como edições da árvore.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};

use trama_core::{FileId, FileKind};

use crate::content::Loaded;
use crate::disk::{self, Entry};
use crate::{Blob, ContentHash, Edit, File, SyncError};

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
    /// O mtime em nanossegundos desde a época Unix; `None` quando o arquivo mudou perto demais do
    /// sync e o mtime não prova que ele continua igual, e o sync seguinte lê o conteúdo de novo.
    pub mtime: Option<i64>,
    /// O hash do conteúdo; num link, do alvo.
    pub hash: ContentHash,
}

impl IndexEntry {
    /// O registro de uma entrada do disco com o conteúdo de `kind` e `hash`, do arquivo `file`.
    pub(crate) fn of(file: FileId, entry: Entry, kind: FileKind, hash: ContentHash) -> Self {
        Self {
            path: entry.path,
            file,
            kind,
            executable: entry.executable,
            size: entry.size,
            mtime: (!entry.unsettled).then_some(entry.mtime),
            hash,
        }
    }

    /// Se a entrada do disco tem o que o índice registra, sem precisar ler o conteúdo.
    fn unchanged(&self, entry: &Entry) -> bool {
        self.size == entry.size
            && self.mtime == Some(entry.mtime)
            && self.executable == entry.executable
            && (self.kind == FileKind::Link) == entry.link
    }

    /// Se o disco tem, no caminho da entrada, outra coisa que não o que ela registra. Confere o
    /// conteúdo mesmo com tamanho e mtime iguais, que não provam que o arquivo continua o mesmo.
    pub(crate) fn changed_on_disk(&self, root: &Path) -> bool {
        let Ok(found) = disk::stat(root, &self.path) else {
            return true;
        };
        if found.link != (self.kind == FileKind::Link)
            || found.executable != self.executable
            || found.size != self.size
        {
            return true;
        }
        disk::read(root, &found).map_or(true, |read| {
            read.hash != self.hash || read.content.kind() != self.kind
        })
    }

    /// Se o disco, por esta entrada, tem o arquivo da linha do tempo como ele está nela: no mesmo
    /// caminho, com o mesmo conteúdo e o mesmo bit de execução.
    pub fn reflects(&self, file: &File) -> bool {
        (&self.path, self.file, self.kind, self.hash, self.executable)
            == (
                &file.path,
                file.id,
                file.content.kind(),
                file.content.hash(),
                file.executable,
            )
    }
}

/// O que um sync traz do disco para a árvore e para o índice.
#[derive(Debug, Clone, Default)]
pub struct Import {
    /// As edições da árvore, numa ordem que só depende do disco e do índice.
    pub edits: Vec<Edit>,
    /// Os blobs dos binários lidos, pelo hash.
    pub blobs: Vec<Blob>,
    /// As entradas do índice que entram ou mudam.
    pub upserted: Vec<IndexEntry>,
    /// Os caminhos que saem do índice.
    pub removed: Vec<String>,
}

/// Compara o checkout em `root` com o índice da montagem e devolve as diferenças.
///
/// Um arquivo com o mesmo tamanho, mtime, tipo e bit de execução do índice não é lido de novo.
/// Um arquivo que sumiu e outro com o mesmo tipo e conteúdo que apareceu contam como renomeação,
/// pareados pela ordem dos caminhos. `excluded` são caminhos relativos à raiz que nunca entram na
/// árvore, como o marcador.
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
    let mut appeared = Vec::new();
    for entry in disk::walk(root, excluded)? {
        let previous = known.remove(entry.path.as_str());
        if previous.is_some_and(|previous| previous.unchanged(&entry)) {
            continue;
        }
        let read = disk::read(root, &entry)?;
        match previous {
            Some(previous) => import.changed(previous, entry, read),
            None => appeared.push((entry, read)),
        }
    }
    let mut gone: HashMap<(FileKind, ContentHash), VecDeque<&IndexEntry>> = HashMap::new();
    for entry in known.into_values() {
        gone.entry((entry.kind, entry.hash))
            .or_default()
            .push_back(entry);
    }
    for (entry, read) in appeared {
        match gone
            .get_mut(&(read.content.kind(), read.hash))
            .and_then(VecDeque::pop_front)
        {
            Some(previous) => import.renamed(previous, entry, read),
            None => import.created(entry, read),
        }
    }
    let mut deleted: Vec<&IndexEntry> = gone.into_values().flatten().collect();
    deleted.sort_by(|a, b| a.path.cmp(&b.path));
    for entry in deleted {
        import.edits.push(Edit::Delete { id: entry.file });
        import.removed.push(entry.path.clone());
    }
    Ok(import)
}

impl Import {
    /// Um arquivo do índice que continua no caminho, com conteúdo ou modo diferente.
    fn changed(&mut self, previous: &IndexEntry, entry: Entry, read: Loaded) {
        let written = read.hash != previous.hash || read.content.kind() != previous.kind;
        if written {
            self.edits.push(Edit::Write {
                id: previous.file,
                content: read.content.clone(),
            });
        }
        self.set_executable(previous, &entry);
        self.index(previous.file, entry, read, written);
    }

    /// Um arquivo do índice que sumiu do caminho e reapareceu em outro, com o mesmo conteúdo.
    fn renamed(&mut self, previous: &IndexEntry, entry: Entry, read: Loaded) {
        self.edits.push(Edit::Rename {
            id: previous.file,
            path: entry.path.clone(),
        });
        self.set_executable(previous, &entry);
        self.removed.push(previous.path.clone());
        self.index(previous.file, entry, read, false);
    }

    /// Um arquivo que o índice não tem.
    fn created(&mut self, entry: Entry, read: Loaded) {
        let id = FileId::new();
        self.edits.push(Edit::Create {
            id,
            path: entry.path.clone(),
            executable: entry.executable,
            content: read.content.clone(),
        });
        self.index(id, entry, read, true);
    }

    fn set_executable(&mut self, previous: &IndexEntry, entry: &Entry) {
        if entry.executable != previous.executable {
            self.edits.push(Edit::SetExecutable {
                id: previous.file,
                executable: entry.executable,
            });
        }
    }

    /// Registra a entrada no índice e, se o conteúdo foi escrito na árvore, guarda o blob.
    fn index(&mut self, file: FileId, entry: Entry, read: Loaded, written: bool) {
        self.upserted
            .push(IndexEntry::of(file, entry, read.content.kind(), read.hash));
        if written && let Some(blob) = read.blob {
            self.blobs.push(Blob {
                hash: read.hash,
                bytes: blob,
            });
        }
    }
}
