//! A adoção: o workspace que abre traz para si um repositório que a busca encontrou dentro dele e
//! que tinha workspace próprio, com o workspace antigo inteiro.

use std::path::Path;

use rusqlite::{OptionalExtension, Transaction, named_params};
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

/// Traz para `workspace` o workspace antigo da pasta, inteiro, e devolve se trouxe.
///
/// Só adota quando o repositório da pasta é a raiz do workspace antigo: o checkout da raiz dele é
/// o checkout da pasta, pertence ao repositório ou, ainda sem repositório, tem o mesmo git common
/// dir (E39). O repositório é o do checkout da pasta ou, sem ele, o do workspace antigo com o mesmo
/// git common dir, e passa a ficar no caminho da pasta. Um repositório que não é a raiz fica onde
/// está, para dois workspaces, um dentro do outro, não trocarem o repositório a cada abertura;
/// também fica quando `workspace` já tem um repositório nesse caminho.
///
/// Adotado, o workspace antigo vem inteiro (E40): todos os checkouts dele, com as threads, e a
/// `mutation_version` de cada thread sobe. Os checkouts dos outros repositórios dele, como um
/// repositório interno de um repositório interno, entram como checkouts comuns, e esses
/// repositórios e o workspace antigo são apagados. A árvore, as linhas do tempo e as montagens de
/// cada checkout ficam como estão.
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
    if !is_root(tx, stray, repository)? {
        return Ok(false);
    }
    // Checkout e threads apontam um para o outro pelo par (id, workspace); no meio da mudança o
    // par fica pela metade, e a SQLite confere as chaves no commit.
    tx.pragma_update(None, "defer_foreign_keys", true)?;
    let others = named_params! {
        ":from": stray.from.as_bytes(),
        ":repository": repository.as_ref().map(RepositoryId::as_bytes),
    };
    tx.execute(
        "UPDATE checkouts SET repository_id = NULL
         WHERE workspace_id = :from AND repository_id IS NOT :repository",
        others,
    )?;
    tx.execute(
        "DELETE FROM repositories WHERE workspace_id = :from AND id IS NOT :repository",
        others,
    )?;
    tx.execute(
        "UPDATE repositories SET workspace_id = :to, path = :path WHERE id = :repository",
        named_params! {
            ":to": workspace.as_bytes(),
            ":path": stray.path.to_string_lossy(),
            ":repository": repository.as_ref().map(RepositoryId::as_bytes),
        },
    )?;
    tx.execute(
        "UPDATE checkouts SET workspace_id = :to, workspace_root = 0 WHERE workspace_id = :from",
        named_params! {
            ":from": stray.from.as_bytes(),
            ":to": workspace.as_bytes(),
        },
    )?;
    tx.execute(
        "UPDATE threads SET workspace_id = :to, mutation_version = mutation_version + 1,
         updated_at = :now
         WHERE workspace_id = :from",
        named_params! {
            ":from": stray.from.as_bytes(),
            ":to": workspace.as_bytes(),
            ":now": now.as_millis(),
        },
    )?;
    tx.execute(
        "DELETE FROM workspaces WHERE id = :from",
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

/// Se o checkout da raiz do workspace antigo é do repositório da pasta: o próprio checkout da
/// pasta, um checkout do repositório ou um checkout ainda sem repositório com o mesmo git common
/// dir.
fn is_root(
    tx: &Transaction<'_>,
    stray: &Stray<'_>,
    repository: Option<RepositoryId>,
) -> Result<bool, DbError> {
    let root: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM checkouts
             WHERE workspace_id = :from AND workspace_root = 1
               AND (id = :checkout OR repository_id = :repository
                    OR (repository_id IS NULL AND git_common_dir = :common))",
            named_params! {
                ":from": stray.from.as_bytes(),
                ":checkout": stray.checkout.as_ref().map(CheckoutId::as_bytes),
                ":repository": repository.as_ref().map(RepositoryId::as_bytes),
                ":common": stray.common,
            },
            |row| row.get(0),
        )
        .optional()?;
    Ok(root.is_some())
}
