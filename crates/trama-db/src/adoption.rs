//! A adoção: o workspace que abre traz para si um repositório que a busca encontrou dentro dele e
//! que pertencia a outro workspace, com os checkouts e as threads.

use std::path::Path;

use rusqlite::{Transaction, named_params};
use trama_core::{CheckoutId, RepositoryId, WorkspaceId};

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

/// Move para `workspace` o repositório de outro workspace a que a pasta pertence, com todos os
/// checkouts dele e as threads desses checkouts.
///
/// O repositório é o do checkout da pasta ou, sem ele, o do outro workspace com o mesmo git common
/// dir. Os checkouts do outro workspace ainda sem repositório e com o mesmo git common dir vão
/// junto. O repositório passa a ficar no caminho da pasta; quando `workspace` já tem um
/// repositório nesse caminho, nada muda e volta `false`.
///
/// Tudo roda na transação de quem chama: ou tudo muda, ou nada.
pub(crate) fn adopt(
    tx: &Transaction<'_>,
    workspace: WorkspaceId,
    stray: &Stray<'_>,
) -> Result<bool, DbError> {
    let repository = repository_of(tx, stray)?;
    if repository.is_some() && repositories::at(tx, workspace, stray.path)?.is_some() {
        return Ok(false);
    }
    // Checkout e threads apontam um para o outro pelo par (id, workspace); no meio da mudança o
    // par fica pela metade, e a SQLite confere as chaves no commit.
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    if let Some(repository) = repository {
        tx.execute(
            "UPDATE repositories SET workspace_id = :to, path = :path WHERE id = :repository",
            named_params! {
                ":repository": repository.as_bytes(),
                ":to": workspace.as_bytes(),
                ":path": stray.path.to_string_lossy(),
            },
        )?;
    }
    tx.execute(
        "UPDATE checkouts SET workspace_id = :to, workspace_root = 0
         WHERE workspace_id = :from
           AND (id = :checkout OR repository_id = :repository
                OR (repository_id IS NULL AND git_common_dir = :common))",
        named_params! {
            ":from": stray.from.as_bytes(),
            ":to": workspace.as_bytes(),
            ":checkout": stray.checkout.as_ref().map(CheckoutId::as_bytes),
            ":repository": repository.as_ref().map(RepositoryId::as_bytes),
            ":common": stray.common,
        },
    )?;
    tx.execute(
        "UPDATE threads SET workspace_id = :to
         WHERE workspace_id = :from
           AND checkout_id IN (SELECT id FROM checkouts WHERE workspace_id = :to)",
        named_params! {
            ":from": stray.from.as_bytes(),
            ":to": workspace.as_bytes(),
        },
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
