//! Os repositórios de um workspace e o vínculo de cada checkout com o seu.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction};
use trama_core::{
    Availability, CheckoutId, Repository, RepositoryId, ThreadId, Timestamp, WorkspaceId,
};

use crate::threads::load_thread;
use crate::{Db, DbError, batch, search};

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
pub fn workspace_root(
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

/// Um checkout a ligar ao repositório do workspace.
pub struct Linking<'a> {
    pub(crate) checkout: CheckoutId,
    /// O repositório a que o checkout já pertence.
    pub(crate) current: Option<RepositoryId>,
    /// A raiz do checkout.
    pub(crate) root: &'a Path,
    /// O git common dir do checkout, se ele tem git.
    pub(crate) common: Option<&'a str>,
}

/// Um repositório do workspace, como a ligação o vê.
struct Known {
    id: RepositoryId,
    path: PathBuf,
    common: String,
}

/// Liga cada checkout ao repositório do workspace com o mesmo git common dir e devolve o
/// repositório de cada um, na ordem dada.
///
/// Um checkout que já pertence a um repositório continua nele, e o git common dir do repositório
/// passa a ser o que o checkout tem agora, para acompanhar um repositório movido. Sem
/// repositório com o git common dir, o checkout entra no repositório registrado no mesmo caminho
/// relativo à raiz do workspace ou vira um repositório novo nesse caminho, quando é a raiz ou uma
/// pasta que a busca de repositórios encontra. Um checkout fora da raiz do workspace, como um
/// worktree git em outro lugar, ou dentro de um repositório interno, como um que veio com um
/// workspace adotado (E38, E40), só entra num repositório que já existe. Cada checkout vê os
/// repositórios que os anteriores criaram.
///
/// Lê os repositórios do workspace uma vez e grava em lote.
pub fn link(
    tx: &Transaction<'_>,
    workspace: WorkspaceId,
    checkouts: &[Linking<'_>],
    now: Timestamp,
) -> Result<Vec<Option<RepositoryId>>, DbError> {
    let workspace_root = workspace_root(tx, workspace)?;
    let mut known = known(tx, workspace)?;
    let mut created = Vec::new();
    let mut moved: Vec<(RepositoryId, &str)> = Vec::new();
    let mut joined = Vec::new();
    let mut linked = Vec::with_capacity(checkouts.len());
    for linking in checkouts {
        let Some(common) = linking.common else {
            linked.push(None);
            continue;
        };
        if let Some(current) = linking.current {
            moved.push((current, common));
            linked.push(Some(current));
            continue;
        }
        let path = workspace_root.as_ref().and_then(|workspace_root| {
            let path = linking.root.strip_prefix(workspace_root).ok()?;
            (path.as_os_str().is_empty() || search::finds(workspace_root, linking.root))
                .then(|| path.to_owned())
        });
        let by_common = known.iter().find(|repository| repository.common == common);
        let repository = match (by_common, path) {
            (Some(repository), _) => repository.id,
            (None, None) => {
                linked.push(None);
                continue;
            }
            (None, Some(path)) => {
                if let Some(repository) =
                    known.iter_mut().find(|repository| repository.path == path)
                {
                    common.clone_into(&mut repository.common);
                    moved.push((repository.id, common));
                    repository.id
                } else {
                    let id = RepositoryId::new();
                    created.push((id, path.to_string_lossy().into_owned(), common));
                    known.push(Known {
                        id,
                        path,
                        common: common.to_owned(),
                    });
                    id
                }
            }
        };
        joined.push((linking.checkout, repository));
        linked.push(Some(repository));
    }
    let owner = workspace.as_bytes();
    let now = now.as_millis();
    let rows: Vec<[&dyn ToSql; 5]> = created
        .iter()
        .map(|(id, path, common)| [id.as_bytes() as &dyn ToSql, owner, path, common, &now])
        .collect();
    batch::insert(
        tx,
        "repositories",
        ["id", "workspace_id", "path", "git_common_dir", "created_at"],
        "",
        &rows,
    )?;
    let rows: Vec<[&dyn ToSql; 2]> = moved
        .iter()
        .map(|(id, common)| [id.as_bytes() as &dyn ToSql, common])
        .collect();
    batch::rows(
        tx,
        "UPDATE repositories SET git_common_dir = moved.column2
         FROM (VALUES {rows}) AS moved WHERE repositories.id = moved.column1",
        &rows,
    )?;
    let rows: Vec<[&dyn ToSql; 2]> = joined
        .iter()
        .map(|(checkout, repository)| {
            [
                checkout.as_bytes() as &dyn ToSql,
                repository.as_bytes() as &dyn ToSql,
            ]
        })
        .collect();
    batch::rows(
        tx,
        "UPDATE checkouts SET repository_id = joined.column2
         FROM (VALUES {rows}) AS joined WHERE checkouts.id = joined.column1",
        &rows,
    )?;
    Ok(linked)
}

/// Os repositórios do workspace, do mais antigo para o mais novo.
fn known(tx: &Transaction<'_>, workspace: WorkspaceId) -> Result<Vec<Known>, DbError> {
    let mut statement = tx.prepare(
        "SELECT id, path, git_common_dir FROM repositories WHERE workspace_id = ?1
         ORDER BY created_at, id",
    )?;
    let rows = statement.query_map([workspace.as_bytes()], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (id, path, common) = row?;
        Ok(Known {
            id: RepositoryId::from_bytes(&id)?,
            path: PathBuf::from(path),
            common,
        })
    })
    .collect()
}

/// Faz o caminho de cada repositório que a busca encontrou acompanhar a pasta dele.
///
/// `found` traz, para cada pasta encontrada, o repositório dela e o caminho relativo à raiz do
/// workspace. Um repositório cujo caminho registrado não está entre as pastas dele, como um
/// repositório movido, passa para a primeira delas, se nenhum outro repositório está nesse
/// caminho. O checkout da raiz conta como a pasta de caminho vazio.
pub fn follow(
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
    let known = known(tx, workspace)?;
    let mut paths: Vec<(&RepositoryId, String)> = Vec::new();
    for (index, (repository, path)) in found.iter().enumerate() {
        if found[..index].iter().any(|(seen, _)| seen == repository) {
            continue;
        }
        let current = known.iter().find(|known| known.id == *repository);
        if current.is_some_and(|current| !at(*repository, &current.path)) {
            paths.push((repository, path.to_string_lossy().into_owned()));
        }
    }
    let rows: Vec<[&dyn ToSql; 2]> = paths
        .iter()
        .map(|(id, path)| [id.as_bytes() as &dyn ToSql, path])
        .collect();
    batch::rows(
        tx,
        "UPDATE OR IGNORE repositories SET path = moved.column2
         FROM (VALUES {rows}) AS moved WHERE repositories.id = moved.column1",
        &rows,
    )
}

/// Os repositórios de um workspace, pelo caminho, cada um com a disponibilidade da pasta.
pub fn listed(conn: &Connection, workspace: WorkspaceId) -> Result<Vec<ListedRepository>, DbError> {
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
            scope(tx, thread.checkout_id)
        })
    }

    /// O escopo de uma thread no checkout, como em [`Db::thread_scope`].
    pub fn checkout_scope(&self, checkout: CheckoutId) -> Result<ThreadScope, DbError> {
        self.read(|tx| scope(tx, checkout))
    }
}

/// O que uma thread no checkout enxerga.
fn scope(tx: &Transaction<'_>, checkout: CheckoutId) -> Result<ThreadScope, DbError> {
    let (root, workspace_root, repository, workspace): (String, bool, Option<Vec<u8>>, Vec<u8>) =
        tx.query_row(
            "SELECT root_path, workspace_root, repository_id, workspace_id FROM checkouts \
             WHERE id = ?1",
            [checkout.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
    let repository = repository
        .map(|bytes| RepositoryId::from_bytes(&bytes))
        .transpose()?;
    let repositories = listed(tx, WorkspaceId::from_bytes(&workspace)?)?
        .into_iter()
        .filter(|listed| workspace_root || Some(listed.repository.id) == repository)
        .collect();
    Ok(ThreadScope {
        root: PathBuf::from(root),
        repositories,
    })
}
