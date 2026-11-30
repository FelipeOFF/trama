//! Os repositórios de um workspace e o vínculo de cada checkout com o seu.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction};
use trama_core::{
    Availability, CheckoutId, Repository, RepositoryId, ThreadId, Timestamp, WorkspaceId,
};

use crate::members::{self, Member};
use crate::threads::load_thread;
use crate::{Db, DbError, batch, search};

/// Um repositório do workspace e se a pasta dele ainda existe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedRepository {
    pub repository: Repository,
    /// A pasta real do repositório: o caminho dele sob a raiz do workspace ou, num workspace
    /// virtual, a raiz do membro.
    pub dir: PathBuf,
    /// Se a pasta do repositório existe.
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
    /// Os membros que a thread enxerga, numa thread na raiz de um workspace virtual; nenhum nas
    /// outras.
    pub members: Vec<Member>,
    /// O membro principal gravado na thread, quando há um.
    pub primary: Option<CheckoutId>,
    /// The projects attached to the thread (#150, L31), by alias, beside its own checkout or the
    /// members of its virtual workspace; none from [`Db::checkout_scope`].
    pub attachments: Vec<Member>,
    /// The real members of attached virtual workspaces, with aliases under the attachment alias.
    pub attached_members: Vec<Member>,
}

impl ThreadScope {
    /// O membro principal (K34): o gravado na thread ou, sem ele, o primeiro pelo apelido.
    pub fn primary(&self) -> Option<&Member> {
        self.primary
            .and_then(|primary| {
                self.members
                    .iter()
                    .find(|member| member.checkout == primary)
            })
            .or_else(|| self.members.first())
    }

    /// As pastas em que a thread trabalha: os membros, num workspace virtual, ou a raiz.
    pub fn folders(&self) -> trama_core::Folders<'_, Member> {
        trama_core::Folders::of(&self.root, &self.members)
    }

    /// As pastas reais em que a thread trabalha, como [`ThreadScope::folders`].
    pub fn roots(&self) -> Vec<PathBuf> {
        self.folders()
            .roots()
            .into_iter()
            .map(Path::to_path_buf)
            .collect()
    }

    /// A pasta inicial do terminal e do agente ACP: o membro principal ou a raiz.
    pub fn start(&self) -> PathBuf {
        self.primary()
            .map_or_else(|| self.root.clone(), |member| member.root.clone())
    }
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

/// A pasta real do repositório: a raiz do membro dele, num workspace virtual, ou o caminho dele
/// sob a raiz. `None` num repositório de workspace virtual que não é de nenhum membro.
fn dir_of(
    repository: &Repository,
    root: Option<&Path>,
    members: Option<&[Member]>,
) -> Option<PathBuf> {
    match members {
        Some(members) => members
            .iter()
            .find(|member| member.repository == Some(repository.id))
            .map(|member| member.root.clone()),
        None => Some(root.map_or_else(
            || repository.path.clone(),
            |root| root.join(&repository.path),
        )),
    }
}

/// Os repositórios de um workspace, pelo caminho, cada um com a disponibilidade da pasta.
pub fn listed(conn: &Connection, workspace: WorkspaceId) -> Result<Vec<ListedRepository>, DbError> {
    let root = workspace_root(conn, workspace)?;
    let virtual_members = members::virtual_members(conn, workspace)?;
    let mut statement = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM repositories WHERE workspace_id = ?1
         ORDER BY path, created_at, id"
    ))?;
    let rows = statement.query_map([workspace.as_bytes()], read_repository)?;
    let mut listed = Vec::new();
    for row in rows {
        let repository = row?.into_repository()?;
        // Num workspace virtual, só os repositórios dos membros contam.
        let Some(dir) = dir_of(&repository, root.as_deref(), virtual_members.as_deref()) else {
            continue;
        };
        let present = (root.is_some() || virtual_members.is_some()) && dir.is_dir();
        listed.push(ListedRepository {
            repository,
            dir,
            availability: if present {
                Availability::Available
            } else {
                Availability::Unavailable
            },
        });
    }
    Ok(listed)
}

impl Db {
    /// A raiz de cada workspace dado, pelo id, numa leitura só: `None` num workspace sem
    /// checkout da raiz.
    pub fn workspace_roots(
        &self,
        workspaces: &[WorkspaceId],
    ) -> Result<std::collections::HashMap<WorkspaceId, Option<PathBuf>>, DbError> {
        let ids: Vec<&[u8; 16]> = workspaces.iter().map(WorkspaceId::as_bytes).collect();
        let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
        self.read(|tx| {
            let found = batch::select(
                tx,
                "SELECT workspace_id, root_path FROM checkouts
                 WHERE workspace_root = 1 AND workspace_id IN ({list})",
                &[],
                &values,
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?)),
            )?;
            let mut roots: std::collections::HashMap<WorkspaceId, Option<PathBuf>> = workspaces
                .iter()
                .map(|workspace| (*workspace, None))
                .collect();
            for (workspace, root) in found {
                roots.insert(
                    WorkspaceId::from_bytes(&workspace)?,
                    Some(PathBuf::from(root)),
                );
            }
            Ok(roots)
        })
    }

    /// Os repositórios de um workspace, pelo caminho, cada um com a disponibilidade da pasta.
    pub fn repositories(&self, workspace: WorkspaceId) -> Result<Vec<ListedRepository>, DbError> {
        self.read(|tx| listed(tx, workspace))
    }

    /// O escopo da thread: na raiz do workspace, o workspace inteiro; num repositório, só ele.
    pub fn thread_scope(&self, thread: ThreadId) -> Result<ThreadScope, DbError> {
        self.read(|tx| {
            let loaded = load_thread(tx, thread)?;
            let mut scope = scope(tx, loaded.checkout_id)?;
            scope.primary = members::primary_of(tx, thread)?;
            isolated_members(tx, thread, &mut scope)?;
            scope.attachments = crate::attachments::attachments_of(tx, thread)?;
            scope.attached_members = crate::attachments::attached_members(tx, thread)?;
            Ok(scope)
        })
    }

    /// O escopo de uma thread no checkout, como em [`Db::thread_scope`].
    pub fn checkout_scope(&self, checkout: CheckoutId) -> Result<ThreadScope, DbError> {
        self.read(|tx| scope(tx, checkout))
    }
}

/// Na raiz de um workspace virtual com checkout isolado (K38), a thread trabalha na cópia: cada
/// membro com uma peça viva passa a ser a pasta dela, e a raiz, a pasta da cópia, onde o terminal
/// acha cada peça pelo apelido.
fn isolated_members(
    tx: &Transaction<'_>,
    thread: ThreadId,
    scope: &mut ThreadScope,
) -> Result<(), DbError> {
    if !scope.folders().is_virtual() {
        return Ok(());
    }
    let owner = crate::children::checkout_owner(tx, thread)?;
    let Some(isolation) = crate::isolation::isolation_of(tx, owner)? else {
        return Ok(());
    };
    if !isolation.is_live() {
        return Ok(());
    }
    for member in &mut scope.members {
        let piece = isolation
            .pieces
            .iter()
            .find(|piece| piece.label == member.alias);
        if let Some((piece, checkout)) = piece.and_then(|piece| Some((piece, piece.checkout?))) {
            if scope.primary == Some(member.checkout) {
                scope.primary = Some(checkout);
            }
            member.root = piece.root.clone();
            member.checkout = checkout;
        }
    }
    scope.root = isolation.root;
    Ok(())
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
    let workspace = WorkspaceId::from_bytes(&workspace)?;
    let repositories = listed(tx, workspace)?
        .into_iter()
        .filter(|listed| workspace_root || Some(listed.repository.id) == repository)
        .collect();
    let members = if workspace_root {
        members::members_of(tx, workspace)?
    } else {
        Vec::new()
    };
    Ok(ThreadScope {
        root: PathBuf::from(root),
        repositories,
        members,
        primary: None,
        attachments: Vec::new(),
        attached_members: Vec::new(),
    })
}
