//! Os repositórios de um workspace e o vínculo de cada checkout com o seu.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use trama_core::{
    Availability, CheckoutId, Repository, RepositoryId, ThreadId, Timestamp, WorkspaceId,
};

use crate::threads::load_thread;
use crate::{Db, DbError, search};

/// Um repositório do workspace e se a pasta dele ainda existe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedRepository {
    pub repository: Repository,
    /// Se a pasta do repositório existe sob a raiz atual do workspace.
    pub availability: Availability,
}

/// O que uma thread enxerga, pelo checkout em que ela trabalha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadScope {
    /// A raiz do checkout da thread.
    pub root: PathBuf,
    /// Os repositórios que a thread enxerga: todos os do workspace, numa thread no checkout da
    /// raiz; só o do checkout, numa thread no checkout de um repositório.
    pub repositories: Vec<ListedRepository>,
}

const COLUMNS: &str = "id, workspace_id, path, git_common_dir, created_at";

struct RawRepository {
    id: Vec<u8>,
    workspace_id: Vec<u8>,
    path: String,
    git_common_dir: String,
    created_at: i64,
}

impl RawRepository {
    fn into_repository(self) -> Result<Repository, DbError> {
        Ok(Repository {
            id: RepositoryId::from_bytes(&self.id)?,
            workspace_id: WorkspaceId::from_bytes(&self.workspace_id)?,
            path: PathBuf::from(self.path),
            git_common_dir: PathBuf::from(self.git_common_dir),
            created_at: Timestamp::from_millis(self.created_at),
        })
    }
}

fn read_repository(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRepository> {
    Ok(RawRepository {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        path: row.get(2)?,
        git_common_dir: row.get(3)?,
        created_at: row.get(4)?,
    })
}

/// A raiz atual do workspace: o caminho registrado do checkout da raiz.
pub(crate) fn workspace_root(
    conn: &Connection,
    workspace: WorkspaceId,
) -> Result<Option<PathBuf>, DbError> {
    let root: Option<String> = conn
        .query_row(
            "SELECT root_path FROM checkouts WHERE workspace_id = ?1 AND workspace_root = 1",
            [workspace.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(root.map(PathBuf::from))
}

/// O repositório do workspace com o git common dir dado, o mais antigo se houver mais de um.
pub(crate) fn with_common_dir(
    tx: &Transaction<'_>,
    workspace: WorkspaceId,
    common: &str,
) -> Result<Option<RepositoryId>, DbError> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT id FROM repositories WHERE workspace_id = ?1 AND git_common_dir = ?2
             ORDER BY created_at, id LIMIT 1",
            params![workspace.as_bytes(), common],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found
        .map(|bytes| RepositoryId::from_bytes(&bytes))
        .transpose()?)
}

/// O repositório do workspace registrado no caminho relativo à raiz dele.
pub(crate) fn at(
    tx: &Transaction<'_>,
    workspace: WorkspaceId,
    path: &Path,
) -> Result<Option<RepositoryId>, DbError> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT id FROM repositories WHERE workspace_id = ?1 AND path = ?2",
            params![workspace.as_bytes(), path.to_string_lossy()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found
        .map(|bytes| RepositoryId::from_bytes(&bytes))
        .transpose()?)
}

/// Liga o checkout ao repositório do workspace com o mesmo git common dir e devolve o
/// repositório.
///
/// Um checkout que já pertence a um repositório continua nele, e o git common dir do repositório
/// passa a ser o que o checkout tem agora, para acompanhar um repositório movido. Sem
/// repositório com o git common dir, o checkout entra no repositório registrado no mesmo caminho
/// relativo à raiz do workspace ou vira um repositório novo nesse caminho, quando é a raiz ou uma
/// pasta que a busca de repositórios encontra. Um checkout fora da raiz do workspace, como um
/// worktree git em outro lugar, ou dentro de um repositório interno, como um que veio com um
/// workspace adotado (E38, E40), só entra num repositório que já existe.
pub(crate) fn link(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    workspace: WorkspaceId,
    root: &Path,
    common: Option<&str>,
    now: Timestamp,
) -> Result<Option<RepositoryId>, DbError> {
    let Some(common) = common else {
        return Ok(None);
    };
    let current: Option<Vec<u8>> = tx.query_row(
        "SELECT repository_id FROM checkouts WHERE id = ?1",
        [checkout.as_bytes()],
        |row| row.get(0),
    )?;
    if let Some(current) = current {
        tx.execute(
            "UPDATE repositories SET git_common_dir = ?2 WHERE id = ?1",
            params![current, common],
        )?;
        return Ok(Some(RepositoryId::from_bytes(&current)?));
    }
    let path = workspace_root(tx, workspace)?.and_then(|workspace_root| {
        let path = root.strip_prefix(&workspace_root).ok()?;
        (path.as_os_str().is_empty() || search::finds(&workspace_root, root))
            .then(|| path.to_owned())
    });
    let repository = match (with_common_dir(tx, workspace, common)?, path) {
        (Some(id), _) => id,
        (None, None) => return Ok(None),
        (None, Some(path)) => match at(tx, workspace, &path)? {
            Some(id) => {
                tx.execute(
                    "UPDATE repositories SET git_common_dir = ?2 WHERE id = ?1",
                    params![id.as_bytes(), common],
                )?;
                id
            }
            None => {
                let id = RepositoryId::new();
                tx.execute(
                    "INSERT INTO repositories (id, workspace_id, path, git_common_dir, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        id.as_bytes(),
                        workspace.as_bytes(),
                        path.to_string_lossy(),
                        common,
                        now.as_millis()
                    ],
                )?;
                id
            }
        },
    };
    tx.execute(
        "UPDATE checkouts SET repository_id = ?2 WHERE id = ?1",
        params![checkout.as_bytes(), repository.as_bytes()],
    )?;
    Ok(Some(repository))
}

/// Faz o caminho de cada repositório que a busca encontrou acompanhar a pasta dele.
///
/// `found` traz, para cada pasta encontrada, o repositório dela e o caminho relativo à raiz do
/// workspace. Um repositório cujo caminho registrado não está entre as pastas dele, como um
/// repositório movido, passa para a primeira delas, se nenhum outro repositório está nesse
/// caminho. O checkout da raiz conta como a pasta de caminho vazio.
pub(crate) fn follow(
    tx: &Transaction<'_>,
    workspace: WorkspaceId,
    found: &[(RepositoryId, PathBuf)],
) -> Result<(), DbError> {
    let root: Option<Option<Vec<u8>>> = tx
        .query_row(
            "SELECT repository_id FROM checkouts WHERE workspace_id = ?1 AND workspace_root = 1",
            [workspace.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    let root = root
        .flatten()
        .map(|bytes| RepositoryId::from_bytes(&bytes))
        .transpose()?;
    let at = |repository: RepositoryId, path: &Path| {
        (root == Some(repository) && path.as_os_str().is_empty())
            || found.contains(&(repository, path.to_owned()))
    };
    for (index, (repository, path)) in found.iter().enumerate() {
        if found[..index].iter().any(|(seen, _)| seen == repository) {
            continue;
        }
        let current: Option<String> = tx
            .query_row(
                "SELECT path FROM repositories WHERE id = ?1 AND workspace_id = ?2",
                params![repository.as_bytes(), workspace.as_bytes()],
                |row| row.get(0),
            )
            .optional()?;
        if current.is_some_and(|current| !at(*repository, Path::new(&current))) {
            tx.execute(
                "UPDATE OR IGNORE repositories SET path = ?2 WHERE id = ?1",
                params![repository.as_bytes(), path.to_string_lossy()],
            )?;
        }
    }
    Ok(())
}

/// Os repositórios de um workspace, pelo caminho, cada um com a disponibilidade da pasta.
pub(crate) fn listed(
    conn: &Connection,
    workspace: WorkspaceId,
) -> Result<Vec<ListedRepository>, DbError> {
    let root = workspace_root(conn, workspace)?;
    let mut statement = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM repositories WHERE workspace_id = ?1
         ORDER BY path, created_at, id"
    ))?;
    let rows = statement.query_map([workspace.as_bytes()], read_repository)?;
    rows.map(|row| {
        let repository = row?.into_repository()?;
        let present = root
            .as_ref()
            .is_some_and(|root| root.join(&repository.path).is_dir());
        Ok(ListedRepository {
            repository,
            availability: if present {
                Availability::Available
            } else {
                Availability::Unavailable
            },
        })
    })
    .collect()
}

impl Db {
    /// Os repositórios de um workspace, pelo caminho, cada um com a disponibilidade da pasta.
    pub fn repositories(&self, workspace: WorkspaceId) -> Result<Vec<ListedRepository>, DbError> {
        self.read(|tx| listed(tx, workspace))
    }

    /// O escopo da thread: na raiz do workspace, o workspace inteiro; num repositório, só ele.
    pub fn thread_scope(&self, thread: ThreadId) -> Result<ThreadScope, DbError> {
        self.read(|tx| {
            let thread = load_thread(tx, thread)?;
            let (root, workspace_root, repository): (String, bool, Option<Vec<u8>>) = tx
                .query_row(
                    "SELECT root_path, workspace_root, repository_id FROM checkouts WHERE id = ?1",
                    [thread.checkout_id.as_bytes()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
            let repository = repository
                .map(|bytes| RepositoryId::from_bytes(&bytes))
                .transpose()?;
            let repositories = listed(tx, thread.workspace_id)?
                .into_iter()
                .filter(|listed| workspace_root || Some(listed.repository.id) == repository)
                .collect();
            Ok(ThreadScope {
                root: PathBuf::from(root),
                repositories,
            })
        })
    }
}
