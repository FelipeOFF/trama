//! O índice dos caminhos do checkout remoto, que o `files/search` usa (J30, J32): montado uma vez
//! por sessão, em segundo plano depois do `initialize`, e guardado na memória. Um `files/edit` ou
//! um `files/patch` que cria ou remove um arquivo o atualiza, e ele é refeito quando passa o prazo
//! de `environments.<nome>.file_index_refresh`, para pegar o que mudou fora do Trama.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;
use trama_fuzzy::PathIndex;

/// Quanto o índice vale quando o `initialize` não diz: o padrão de
/// `environments.<nome>.file_index_refresh`.
pub const REFRESH: Duration = Duration::from_secs(5 * 60);

/// O índice de uma sessão.
#[derive(Debug)]
pub struct FileIndex {
    root: PathBuf,
    refresh: Duration,
    /// O índice montado e quando. A trava fica com quem monta, e quem busca espera a montagem.
    built: Mutex<Option<Built>>,
}

#[derive(Debug)]
struct Built {
    index: Arc<PathIndex>,
    at: Instant,
}

impl FileIndex {
    /// O índice do checkout em `root`, que vale por `refresh`, começando a montagem em segundo
    /// plano.
    pub fn start(root: PathBuf, refresh: Duration) -> Arc<Self> {
        let index = Arc::new(Self {
            root,
            refresh,
            built: Mutex::new(None),
        });
        let building = Arc::clone(&index);
        tokio::spawn(async move {
            // Um checkout que não se lê dá o erro na primeira busca, que tenta de novo.
            let _ = building.get().await;
        });
        index
    }

    /// O índice, montado de novo quando ainda não há um ou quando o prazo passou.
    pub async fn get(&self) -> io::Result<Arc<PathIndex>> {
        let mut built = self.built.lock().await;
        if let Some(current) = built
            .as_ref()
            .filter(|current| current.at.elapsed() < self.refresh)
        {
            return Ok(Arc::clone(&current.index));
        }
        let root = self.root.clone();
        let index = tokio::task::spawn_blocking(move || PathIndex::build(&root))
            .await
            .map_err(io::Error::other)??;
        let index = Arc::new(index);
        *built = Some(Built {
            index: Arc::clone(&index),
            at: Instant::now(),
        });
        drop(built);
        Ok(index)
    }

    /// Atualiza o índice com os caminhos que uma edição tocou: o que existe como arquivo entra, e o
    /// que não existe mais sai. Sem índice montado, a próxima busca já monta com eles.
    pub async fn touched(&self, paths: &[PathBuf]) {
        let mut built = self.built.lock().await;
        let Some(current) = built.as_mut() else {
            return;
        };
        let mut known: BTreeSet<String> = current.index.paths().iter().cloned().collect();
        let mut changed = false;
        for path in paths {
            let Some(relative) = self.relative(path) else {
                continue;
            };
            changed |= if path.is_file() {
                known.insert(relative)
            } else {
                known.remove(&relative)
            };
        }
        if changed {
            current.index = Arc::new(PathIndex::from_paths(
                self.root.clone(),
                known.iter().map(String::as_str),
            ));
        }
        drop(built);
    }

    /// O caminho relativo à raiz, com `/` entre os componentes; `None` fora dela.
    fn relative(&self, path: &Path) -> Option<String> {
        let canonical = self.root.canonicalize().ok();
        let inside = path
            .strip_prefix(&self.root)
            .ok()
            .or_else(|| path.strip_prefix(canonical.as_ref()?).ok())?;
        let parts: Option<Vec<&str>> = inside
            .components()
            .map(|component| match component {
                Component::Normal(part) => part.to_str(),
                _ => None,
            })
            .collect();
        let parts = parts.filter(|parts| !parts.is_empty())?;
        Some(parts.join("/"))
    }
}
