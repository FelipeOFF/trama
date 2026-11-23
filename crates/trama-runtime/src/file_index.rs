//! Os índices dos caminhos dos checkouts (J30, J32): um por raiz, em memória no processo, montado
//! numa thread em segundo plano, para um prompt que não cita arquivo não esperar por ele.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::watch;
use trama_fuzzy::PathIndex;

/// Monta o índice de um checkout.
pub type BuildIndex = Arc<dyn Fn(&Path) -> io::Result<PathIndex> + Send + Sync>;

/// O índice de uma raiz, quando a montagem termina.
type Slot = watch::Receiver<Option<Arc<PathIndex>>>;

/// Os índices das raízes que o processo já pediu.
pub struct FileIndexes {
    build: BuildIndex,
    roots: Mutex<HashMap<PathBuf, Slot>>,
}

impl fmt::Debug for FileIndexes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileIndexes").finish_non_exhaustive()
    }
}

impl FileIndexes {
    pub fn new(build: BuildIndex) -> Self {
        Self {
            build,
            roots: Mutex::default(),
        }
    }

    /// Começa a montar o índice de `root` em segundo plano, se o processo ainda não o pediu.
    pub fn start(&self, root: &Path) -> Slot {
        let mut roots = self.roots.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = roots.get(root) {
            return slot.clone();
        }
        let (sender, slot) = watch::channel(None);
        roots.insert(root.to_path_buf(), slot.clone());
        drop(roots);
        let build = Arc::clone(&self.build);
        let path = root.to_path_buf();
        // Uma thread solta, e não o `spawn_blocking`: o fim do processo não espera um checkout
        // grande terminar de ser percorrido.
        let spawned = std::thread::Builder::new()
            .name("trama-file-index".to_owned())
            .spawn(move || {
                let index = members_index(&build, &path).unwrap_or_else(|| {
                    build(&path).unwrap_or_else(|error| {
                        tracing::warn!(root = %path.display(), %error, "file index build failed");
                        PathIndex::from_paths(path.clone(), [])
                    })
                });
                let _ = sender.send(Some(Arc::new(index)));
            });
        if let Err(error) = spawned {
            tracing::warn!(%error, "file index thread did not start");
        }
        slot
    }

    /// O índice de `root`, esperando a montagem terminar. Uma montagem que não pôde rodar dá um
    /// índice vazio.
    pub async fn get(&self, root: &Path) -> Arc<PathIndex> {
        let mut slot = self.start(root);
        match slot.wait_for(Option::is_some).await {
            Ok(index) => index.as_ref().map_or_else(|| empty(root), Arc::clone),
            Err(_) => empty(root),
        }
    }
}

/// O índice da raiz de um workspace virtual: os arquivos de cada membro, com o apelido na frente
/// (`api/src/x.rs`). `None` num checkout comum.
fn members_index(build: &BuildIndex, root: &Path) -> Option<PathIndex> {
    let members = trama_extensions::claude_code::members(root)?;
    let mut paths = Vec::new();
    for (alias, member) in members {
        match build(&member) {
            Ok(index) => paths.extend(index.paths().iter().map(|path| format!("{alias}/{path}"))),
            Err(error) => {
                tracing::warn!(root = %member.display(), %error, "file index build failed");
            }
        }
    }
    Some(PathIndex::from_paths(
        root,
        paths.iter().map(String::as_str),
    ))
}

fn empty(root: &Path) -> Arc<PathIndex> {
    Arc::new(PathIndex::from_paths(root, []))
}
