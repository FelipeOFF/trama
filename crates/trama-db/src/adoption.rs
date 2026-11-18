//! A adoção: o workspace que abre traz para si um repositório que a busca encontrou dentro dele e
//! que tinha workspace próprio, com o workspace antigo inteiro.

use std::path::{Path, PathBuf};

use rusqlite::{ToSql, Transaction};
use trama_core::{CheckoutId, RepositoryId, Timestamp, WorkspaceId};

use crate::{DbError, batch};

/// Uma pasta que a busca encontrou no workspace e que pertence a outro.
pub struct Stray<'a> {
    /// O workspace a que a pasta pertence hoje.
    pub(crate) from: WorkspaceId,
    /// O checkout da pasta, quando ela já é um.
    pub(crate) checkout: Option<CheckoutId>,
    /// O repositório do checkout da pasta, quando ele tem um.
    pub(crate) repository: Option<RepositoryId>,
    /// O git common dir da pasta.
    pub(crate) common: Option<&'a str>,
    /// O caminho da pasta relativo à raiz do workspace que abre.
    pub(crate) path: &'a Path,
}

/// Traz para `workspace` os workspaces antigos das pastas, inteiros, e devolve os que trouxe.
///
/// Só adota quando o repositório da pasta é a raiz do workspace antigo: o checkout da raiz dele é
/// o checkout da pasta, pertence ao repositório ou, ainda sem repositório, tem o mesmo git common
/// dir (E39). O repositório é o do checkout da pasta ou, sem ele, o do workspace antigo com o mesmo
/// git common dir, o mais antigo, e passa a ficar no caminho da pasta. Um repositório que não é a
/// raiz fica onde está, para dois workspaces, um dentro do outro, não trocarem o repositório a cada
/// abertura; também fica quando `workspace` já tem um repositório nesse caminho.
///
/// Adotado, o workspace antigo vem inteiro (E40): todos os checkouts dele, com as threads, e a
/// `mutation_version` de cada thread sobe. Os checkouts dos outros repositórios dele, como um
/// repositório interno de um repositório interno, entram como checkouts comuns, e esses
/// repositórios e o workspace antigo são apagados. A árvore, as linhas do tempo e as montagens de
/// cada checkout ficam como estão.
///
/// Lê e grava em lote, numa consulta ou num statement por tabela, e tudo roda na transação de quem
/// chama: ou tudo muda, ou nada.
pub fn adopt(
    tx: &Transaction<'_>,
    now: Timestamp,
    workspace: WorkspaceId,
    strays: &[Stray<'_>],
) -> Result<Vec<WorkspaceId>, DbError> {
    if strays.is_empty() {
        return Ok(Vec::new());
    }
    let mut involved: Vec<WorkspaceId> = strays.iter().map(|stray| stray.from).collect();
    involved.push(workspace);
    involved.sort();
    involved.dedup();
    let mut repositories = repositories_of(tx, &involved)?;
    let roots = roots_of(tx, &involved)?;
    let mut adopted: Vec<(WorkspaceId, Option<RepositoryId>, &Path)> = Vec::new();
    for stray in strays {
        if adopted.iter().any(|(from, _, _)| *from == stray.from) {
            continue;
        }
        let repository = stray.repository.or_else(|| {
            let common = stray.common?;
            repositories
                .iter()
                .find(|known| known.workspace == stray.from && known.common == common)
                .map(|known| known.id)
        });
        let taken = repositories
            .iter()
            .any(|known| known.workspace == workspace && known.path == stray.path);
        if repository.is_some() && taken {
            continue;
        }
        let Some(root) = roots.iter().find(|root| root.workspace == stray.from) else {
            continue;
        };
        let is_root = is_origin(root, stray, repository);
        if !is_root {
            continue;
        }
        if let Some(moved) = repositories
            .iter_mut()
            .find(|known| Some(known.id) == repository)
        {
            moved.workspace = workspace;
            moved.path = stray.path.to_path_buf();
        }
        adopted.push((stray.from, repository, stray.path));
    }
    if adopted.is_empty() {
        return Ok(Vec::new());
    }
    move_whole(tx, now, workspace, &adopted)?;
    Ok(adopted.into_iter().map(|(from, _, _)| from).collect())
}

/// Grava a adoção dos workspaces antigos: o repositório de cada um vai para o caminho dele em
/// `workspace`, e o resto do workspace antigo vem junto.
fn move_whole(
    tx: &Transaction<'_>,
    now: Timestamp,
    workspace: WorkspaceId,
    adopted: &[(WorkspaceId, Option<RepositoryId>, &Path)],
) -> Result<(), DbError> {
    // Checkout e threads apontam um para o outro pelo par (id, workspace); no meio da mudança o
    // par fica pela metade, e a SQLite confere as chaves no commit.
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    let to = workspace.as_bytes();
    let paths: Vec<(&[u8; 16], String)> = adopted
        .iter()
        .filter_map(|(_, repository, path)| {
            Some((
                repository.as_ref()?.as_bytes(),
                path.to_string_lossy().into_owned(),
            ))
        })
        .collect();
    let rows: Vec<[&dyn ToSql; 3]> = paths
        .iter()
        .map(|(id, path)| [*id as &dyn ToSql, path, to])
        .collect();
    batch::rows(
        tx,
        "UPDATE repositories SET workspace_id = moved.column3, path = moved.column2
         FROM (VALUES {rows}) AS moved WHERE repositories.id = moved.column1",
        &rows,
    )?;
    let from: Vec<&dyn ToSql> = adopted
        .iter()
        .map(|(from, _, _)| from.as_bytes() as &dyn ToSql)
        .collect();
    // O que ficou nos workspaces antigos são os outros repositórios: os checkouts deles viram
    // checkouts comuns, e eles saem.
    batch::execute(
        tx,
        "UPDATE checkouts SET repository_id = NULL
         WHERE repository_id IN (SELECT id FROM repositories WHERE workspace_id IN ({list}))",
        &[],
        &from,
    )?;
    batch::execute(
        tx,
        "DELETE FROM repositories WHERE workspace_id IN ({list})",
        &[],
        &from,
    )?;
    batch::execute(
        tx,
        "UPDATE checkouts SET workspace_id = ?, workspace_root = 0 WHERE workspace_id IN ({list})",
        &[to],
        &from,
    )?;
    batch::execute(
        tx,
        "UPDATE threads SET workspace_id = ?, mutation_version = mutation_version + 1,
         updated_at = ? WHERE workspace_id IN ({list})",
        &[to, &now.as_millis()],
        &from,
    )?;
    batch::execute(
        tx,
        "DELETE FROM workspaces WHERE id IN ({list})",
        &[],
        &from,
    )
}

/// Um repositório de um dos workspaces da adoção.
struct Known {
    id: RepositoryId,
    workspace: WorkspaceId,
    path: PathBuf,
    common: String,
}

/// Os repositórios dos workspaces, do mais antigo para o mais novo.
fn repositories_of(
    tx: &Transaction<'_>,
    workspaces: &[WorkspaceId],
) -> Result<Vec<Known>, DbError> {
    let ids: Vec<&dyn ToSql> = workspaces
        .iter()
        .map(|id| id.as_bytes() as &dyn ToSql)
        .collect();
    let mut rows = batch::select(
        tx,
        "SELECT id, workspace_id, path, git_common_dir, created_at FROM repositories
         WHERE workspace_id IN ({list})",
        &[],
        &ids,
        |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        },
    )?;
    rows.sort_by(|a, b| (a.4, &a.0).cmp(&(b.4, &b.0)));
    rows.into_iter()
        .map(|(id, workspace, path, common, _)| {
            Ok(Known {
                id: RepositoryId::from_bytes(&id)?,
                workspace: WorkspaceId::from_bytes(&workspace)?,
                path: PathBuf::from(path),
                common,
            })
        })
        .collect()
}

/// O checkout da raiz de um dos workspaces da adoção.
struct Root {
    id: CheckoutId,
    workspace: WorkspaceId,
    repository: Option<RepositoryId>,
    common: Option<String>,
}

fn roots_of(tx: &Transaction<'_>, workspaces: &[WorkspaceId]) -> Result<Vec<Root>, DbError> {
    let ids: Vec<&dyn ToSql> = workspaces
        .iter()
        .map(|id| id.as_bytes() as &dyn ToSql)
        .collect();
    batch::select(
        tx,
        "SELECT id, workspace_id, repository_id, git_common_dir FROM checkouts
         WHERE workspace_root = 1 AND workspace_id IN ({list})",
        &[],
        &ids,
        |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, Option<Vec<u8>>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        },
    )?
    .into_iter()
    .map(|(id, workspace, repository, common)| {
        Ok(Root {
            id: CheckoutId::from_bytes(&id)?,
            workspace: WorkspaceId::from_bytes(&workspace)?,
            repository: repository
                .map(|bytes| RepositoryId::from_bytes(&bytes))
                .transpose()?,
            common,
        })
    })
    .collect()
}

fn is_origin(root: &Root, stray: &Stray<'_>, repository: Option<RepositoryId>) -> bool {
    Some(root.id) == stray.checkout
        || (repository.is_some() && root.repository == repository)
        || (root.repository.is_none()
            && root.common.is_some()
            && root.common.as_deref() == stray.common)
}
