//! A adoção: o workspace que abre traz para si um repositório que a busca encontrou dentro dele e
//! que tinha workspace próprio, com os checkouts e as threads.

use std::path::{Path, PathBuf};

use rusqlite::{Transaction, named_params, params};
use trama_core::{CheckoutId, RepositoryId, Timestamp, WorkspaceId};

use crate::{DbError, repositories};

/// Uma pasta que a busca encontrou no workspace e que pertence a outro.
pub(crate) struct Stray<'a> {
    /// O workspace a que a pasta pertence hoje.
    pub(crate) from: WorkspaceId,
    /// O checkout da pasta, quando ela já é um.
    pub(crate) checkout: Option<CheckoutId>,
    /// O git common dir da pasta.
    pub(crate) common: Option<&'a str>,
    /// O caminho da pasta relativo à raiz do workspace que abre.
    pub(crate) path: &'a Path,
}

/// Os checkouts do repositório no workspace antigo: o da pasta, os do repositório e os ainda sem
/// repositório com o mesmo git common dir. `{c}` é o nome da tabela `checkouts` na consulta.
const OF_REPOSITORY: &str = "{c}.workspace_id = :from
    AND ({c}.id = :checkout OR {c}.repository_id = :repository
         OR ({c}.repository_id IS NULL AND {c}.git_common_dir = :common))";

/// Um checkout que a adoção leva.
struct Moved {
    id: Vec<u8>,
    root: PathBuf,
    workspace_root: bool,
}

/// Move para `workspace` o repositório de outro workspace a que a pasta pertence, com todos os
/// checkouts dele e as threads desses checkouts; a `mutation_version` de cada thread movida sobe.
///
/// O repositório é o do checkout da pasta ou, sem ele, o do outro workspace com o mesmo git common
/// dir. Vão junto os checkouts do outro workspace ainda sem repositório e com o mesmo git common
/// dir, e os que montam uma linha do tempo de uma árvore nascida nesses checkouts: a árvore, que
/// fica no workspace do checkout onde nasceu, as linhas do tempo e as montagens ficam como estão. O repositório passa a ficar no caminho da pasta.
///
/// Nada muda, e volta `false`, quando `workspace` já tem um repositório nesse caminho ou quando o
/// repositório é um repositório interno do outro workspace: um checkout dele fica dentro da raiz
/// do outro, sem ser a raiz. Assim dois workspaces, um dentro do outro, não trocam o repositório a
/// cada abertura. O outro workspace, se ficar sem checkouts nem repositórios, é apagado; com algum
/// deles, continua existindo com o que sobrou.
///
/// Tudo roda na transação de quem chama: ou tudo muda, ou nada.
pub(crate) fn adopt(
    tx: &Transaction<'_>,
    now: Timestamp,
    workspace: WorkspaceId,
    stray: &Stray<'_>,
) -> Result<bool, DbError> {
    let repository = repository_of(tx, stray)?;
    if repository.is_some() && repositories::at(tx, workspace, stray.path)?.is_some() {
        return Ok(false);
    }
    let moved = moved(tx, stray, repository)?;
    if is_inner(tx, stray.from, &moved)? {
        return Ok(false);
    }
    // Checkout e threads apontam um para o outro pelo par (id, workspace); no meio da mudança o
    // par fica pela metade, e a SQLite confere as chaves no commit.
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    if let Some(repository) = repository {
        tx.execute(
            "UPDATE repositories SET workspace_id = ?2, path = ?3 WHERE id = ?1",
            params![
                repository.as_bytes(),
                workspace.as_bytes(),
                stray.path.to_string_lossy()
            ],
        )?;
    }
    for checkout in &moved {
        tx.execute(
            "UPDATE checkouts SET workspace_id = ?2, workspace_root = 0 WHERE id = ?1",
            params![checkout.id, workspace.as_bytes()],
        )?;
    }
    tx.execute(
        "UPDATE threads SET workspace_id = :to, mutation_version = mutation_version + 1,
         updated_at = :now
         WHERE workspace_id = :from
           AND checkout_id IN (SELECT id FROM checkouts WHERE workspace_id = :to)",
        named_params! {
            ":from": stray.from.as_bytes(),
            ":to": workspace.as_bytes(),
            ":now": now.as_millis(),
        },
    )?;
    tx.execute(
        "DELETE FROM workspaces WHERE id = :from
           AND NOT EXISTS (SELECT 1 FROM checkouts WHERE workspace_id = :from)
           AND NOT EXISTS (SELECT 1 FROM repositories WHERE workspace_id = :from)",
        named_params! { ":from": stray.from.as_bytes() },
    )?;
    Ok(true)
}

/// O repositório do outro workspace a que a pasta pertence.
fn repository_of(tx: &Transaction<'_>, stray: &Stray<'_>) -> Result<Option<RepositoryId>, DbError> {
    if let Some(checkout) = stray.checkout {
        let own: Option<Vec<u8>> = tx.query_row(
            "SELECT repository_id FROM checkouts WHERE id = ?1",
            [checkout.as_bytes()],
            |row| row.get(0),
        )?;
        if let Some(own) = own {
            return Ok(Some(RepositoryId::from_bytes(&own)?));
        }
    }
    match stray.common {
        Some(common) => repositories::with_common_dir(tx, stray.from, common),
        None => Ok(None),
    }
}

/// Os checkouts que a adoção leva: os do repositório e os que montam uma linha do tempo de uma
/// árvore nascida num deles, do sync ou de uma revisão git.
fn moved(
    tx: &Transaction<'_>,
    stray: &Stray<'_>,
    repository: Option<RepositoryId>,
) -> Result<Vec<Moved>, DbError> {
    let mut statement = tx.prepare(&format!(
        "SELECT id, root_path, workspace_root FROM checkouts
         WHERE {own} OR (workspace_id = :from AND id IN (
             SELECT mounts.checkout_id FROM mounts
             JOIN timelines ON timelines.id = mounts.timeline_id
             WHERE timelines.tree_id IN (
                 SELECT trees.id FROM trees
                 JOIN checkouts AS direct ON direct.id = trees.checkout_id
                 WHERE {direct})))
         ORDER BY created_at, id",
        own = OF_REPOSITORY.replace("{c}", "checkouts"),
        direct = OF_REPOSITORY.replace("{c}", "direct"),
    ))?;
    let rows = statement.query_map(
        named_params! {
            ":from": stray.from.as_bytes(),
            ":checkout": stray.checkout.as_ref().map(CheckoutId::as_bytes),
            ":repository": repository.as_ref().map(RepositoryId::as_bytes),
            ":common": stray.common,
        },
        |row| {
            Ok(Moved {
                id: row.get(0)?,
                root: PathBuf::from(row.get::<_, String>(1)?),
                workspace_root: row.get(2)?,
            })
        },
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Se o repositório é interno do outro workspace: a raiz do outro não vai junto, e um checkout que
/// vai fica dentro dessa raiz.
fn is_inner(tx: &Transaction<'_>, from: WorkspaceId, moved: &[Moved]) -> Result<bool, DbError> {
    let Some(old_root) = repositories::workspace_root(tx, from)? else {
        return Ok(false);
    };
    let owns_root = moved.iter().any(|checkout| checkout.workspace_root);
    let inside = moved
        .iter()
        .any(|checkout| checkout.root != old_root && checkout.root.starts_with(&old_root));
    Ok(!owns_root && inside)
}
