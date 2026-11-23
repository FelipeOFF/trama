//! O `git/status`: o remote, o HEAD e a branch de cada repositório pedido, sem fetch.

use std::ffi::OsString;
use std::path::{Component, Path};
use trama_remote_protocol::{Error, GitRepository, RepositoryStatus};

use crate::rpc::invalid_params;

/// Como está o repositório no caminho relativo à raiz. Um caminho fora da raiz é recusado com o
/// erro das tools.
pub async fn status(
    root: &Path,
    path: &str,
    env: &[(OsString, OsString)],
) -> Result<RepositoryStatus, Error> {
    let inside = Path::new(path)
        .components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    if !inside {
        return Err(outside(path));
    }
    let lexical = root.join(path);
    if std::fs::symlink_metadata(&lexical).is_err() {
        return Ok(absent(path));
    }
    let resolved = trama_tools::path::resolve(root, if path.is_empty() { "." } else { path })
        .map_err(invalid_params)?;
    if !resolved.real.is_dir() {
        return Ok(absent(path));
    }
    let git = if resolved.real.join(".git").exists() {
        Some(repository(&resolved.real, env).await)
    } else {
        None
    };
    Ok(RepositoryStatus {
        path: path.to_owned(),
        exists: true,
        git,
    })
}

fn outside(path: &str) -> Error {
    invalid_params(format!(
        "`{path}` is outside the checkout; tools only reach files inside it."
    ))
}

fn absent(path: &str) -> RepositoryStatus {
    RepositoryStatus {
        path: path.to_owned(),
        exists: false,
        git: None,
    }
}

/// O remote, o HEAD e a branch do repositório na pasta.
async fn repository(dir: &Path, env: &[(OsString, OsString)]) -> GitRepository {
    let read = trama_tools::git::repository(dir, env).await;
    GitRepository {
        remote_url: read.remote_url,
        head: read.head,
        branch: read.branch,
    }
}
