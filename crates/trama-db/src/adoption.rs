//! A adoção: o workspace que abre traz para si um repositório que a busca encontrou dentro dele e
//! que tinha workspace próprio, com os checkouts e as threads.

use std::path::{Path, PathBuf};

use rusqlite::{Transaction, named_params};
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

/// Os checkouts que a adoção leva, no workspace antigo: os do repositório, o da pasta e os ainda
/// sem repositório com o mesmo git common dir.
const MOVED: &str = "workspace_id = :from
    AND (id = :checkout OR repository_id = :repository
         OR (repository_id IS NULL AND git_common_dir = :common))";

/// Move para `workspace` o repositório de outro workspace a que a pasta pertence, com todos os
/// checkouts dele e as threads desses checkouts; a `mutation_version` de cada thread movida sobe.
///
/// O repositório é o do checkout da pasta ou, sem ele, o do outro workspace com o mesmo git common
/// dir. Os checkouts do outro workspace ainda sem repositório e com o mesmo git common dir vão
/// junto. O repositório passa a ficar no caminho da pasta.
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
    let checkout = stray.checkout.as_ref().map(CheckoutId::as_bytes);
    let repository_bytes = repository.as_ref().map(RepositoryId::as_bytes);
    if is_inner(tx, stray, checkout, repository_bytes)? {
        return Ok(false);
    }
    // Checkout e threads apontam um para o outro pelo par (id, workspace); no meio da mudança o
    // par fica pela metade, e a SQLite confere as chaves no commit.
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    if let Some(repository) = repository_bytes {
        tx.execute(
            "UPDATE repositories SET workspace_id = :to, path = :path WHERE id = :repository",
            named_params! {
                ":repository": repository,
                ":to": workspace.as_bytes(),
                ":path": stray.path.to_string_lossy(),
            },
        )?;
    }
    tx.execute(
        &format!("UPDATE checkouts SET workspace_id = :to, workspace_root = 0 WHERE {MOVED}"),
        named_params! {
            ":from": stray.from.as_bytes(),
            ":to": workspace.as_bytes(),
            ":checkout": checkout,
            ":repository": repository_bytes,
            ":common": stray.common,
        },
    )?;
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

/// Se o repositório é interno do outro workspace: a raiz do outro não é um checkout dele, e um
/// checkout dele fica dentro dessa raiz.
fn is_inner(
    tx: &Transaction<'_>,
    stray: &Stray<'_>,
    checkout: Option<&[u8; 16]>,
    repository: Option<&[u8; 16]>,
) -> Result<bool, DbError> {
    let Some(old_root) = repositories::workspace_root(tx, stray.from)? else {
        return Ok(false);
    };
    let mut statement = tx.prepare(&format!(
        "SELECT root_path, workspace_root FROM checkouts WHERE {MOVED}"
    ))?;
    let moved = statement
        .query_map(
            named_params! {
                ":from": stray.from.as_bytes(),
                ":checkout": checkout,
                ":repository": repository,
                ":common": stray.common,
            },
            |row| {
                Ok((
                    PathBuf::from(row.get::<_, String>(0)?),
                    row.get::<_, bool>(1)?,
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    let owns_root = moved.iter().any(|(_, root)| *root);
    let inside = moved
        .iter()
        .any(|(path, _)| path != &old_root && path.starts_with(&old_root));
    Ok(!owns_root && inside)
}
