//! A montagem de uma linha do tempo num diretório novo, que vira outro checkout do workspace, e
//! a consulta que diz antes se o diretório serve.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use trama_core::{Checkout, CheckoutId, Identity, TimelineId, TreeId, Vcs, WorkspaceId};
use trama_sync::{Content, ContentHash, SyncError};

use crate::marker::{self, Kind, Marker};
use crate::workspaces::{self, target_path};
use crate::{Db, DbError, sync, trees};

/// Se uma linha do tempo pode ser montada num diretório.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MountAvailability {
    /// O diretório não existe ou está vazio: a montagem o cria, se preciso, e escreve nele a
    /// linha do tempo.
    Available,
    /// O diretório não serve; quem mostra a ação a desabilita com o motivo.
    Unavailable(MountUnavailable),
}

/// Por que um diretório não serve para montar uma linha do tempo.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MountUnavailable {
    /// O diretório já tem arquivos que o Trama não conhece; adotá-los fica fora da montagem.
    #[error("{dir} já tem arquivos; uma linha do tempo só é montada num diretório novo ou vazio")]
    NotEmpty {
        /// O diretório pedido.
        dir: PathBuf,
    },
    /// O diretório é o de um checkout.
    #[error("{dir} já é o diretório do checkout {checkout}")]
    IsCheckout {
        /// O diretório pedido.
        dir: PathBuf,
        /// O checkout do diretório.
        checkout: CheckoutId,
    },
    /// O diretório fica dentro de um checkout, cujo sync o leria como arquivos dele.
    #[error("{dir} fica dentro do checkout em {checkout_root}")]
    InsideCheckout {
        /// O diretório pedido.
        dir: PathBuf,
        /// O checkout mais próximo que contém o diretório.
        checkout: CheckoutId,
        /// A raiz desse checkout.
        checkout_root: PathBuf,
    },
    /// Um checkout fica dentro do diretório, que passaria a ter os arquivos dele.
    #[error("{dir} contém o checkout em {checkout_root}")]
    ContainsCheckout {
        /// O diretório pedido.
        dir: PathBuf,
        /// Um checkout dentro do diretório.
        checkout: CheckoutId,
        /// A raiz desse checkout.
        checkout_root: PathBuf,
    },
}

/// As raízes registradas de todos os checkouts, de todos os workspaces, do mais antigo para o
/// mais novo.
fn checkout_roots(conn: &Connection) -> Result<Vec<(CheckoutId, PathBuf)>, DbError> {
    let mut statement =
        conn.prepare("SELECT id, root_path FROM checkouts ORDER BY created_at, id")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (id, root) = row?;
        Ok((CheckoutId::from_bytes(&id)?, PathBuf::from(root)))
    })
    .collect()
}

/// O diretório canônico da montagem e, se ele não serve, o motivo; a consulta e a ação decidem
/// por esta função.
///
/// Um checkout igual, em volta ou dentro do diretório pesa mais que os arquivos dele: o motivo
/// diz com qual checkout a montagem se misturaria.
fn decide(conn: &Connection, dir: &Path) -> Result<(PathBuf, Option<MountUnavailable>), DbError> {
    let (dir, exists) = target_path(dir)?;
    let roots = checkout_roots(conn)?;
    if let Some((checkout, _)) = roots.iter().find(|(_, root)| *root == dir) {
        let reason = MountUnavailable::IsCheckout {
            dir: dir.clone(),
            checkout: *checkout,
        };
        return Ok((dir, Some(reason)));
    }
    if let Some((checkout, root)) = roots
        .iter()
        .filter(|(_, root)| dir.starts_with(root))
        .max_by_key(|(_, root)| root.components().count())
    {
        let reason = MountUnavailable::InsideCheckout {
            dir: dir.clone(),
            checkout: *checkout,
            checkout_root: root.clone(),
        };
        return Ok((dir, Some(reason)));
    }
    if let Some((checkout, root)) = roots.iter().find(|(_, root)| root.starts_with(&dir)) {
        let reason = MountUnavailable::ContainsCheckout {
            dir: dir.clone(),
            checkout: *checkout,
            checkout_root: root.clone(),
        };
        return Ok((dir, Some(reason)));
    }
    if exists && has_entries(&dir)? {
        let reason = MountUnavailable::NotEmpty { dir: dir.clone() };
        return Ok((dir, Some(reason)));
    }
    Ok((dir, None))
}

fn has_entries(dir: &Path) -> Result<bool, DbError> {
    let mut entries = fs::read_dir(dir).map_err(|error| DbError::InvalidDirectory {
        path: dir.to_path_buf(),
        reason: error.to_string(),
    })?;
    Ok(entries.next().is_some())
}

/// O workspace da árvore: o dos checkouts que montam as linhas do tempo dela.
fn tree_workspace(conn: &Connection, tree: TreeId) -> Result<WorkspaceId, DbError> {
    let found: Option<Vec<u8>> = conn
        .query_row(
            "SELECT checkouts.workspace_id FROM mounts
             JOIN checkouts ON checkouts.id = mounts.checkout_id
             JOIN timelines ON timelines.id = mounts.timeline_id
             WHERE timelines.tree_id = ?1
             ORDER BY checkouts.created_at, checkouts.id LIMIT 1",
            [tree.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    let found = found.ok_or_else(|| DbError::NotFound {
        entity: "workspace da árvore",
        id: tree.to_string(),
    })?;
    Ok(WorkspaceId::from_bytes(&found)?)
}

fn write_error(path: &Path, error: impl ToString) -> DbError {
    DbError::Sync(SyncError::Write {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })
}

/// Escreve a linha do tempo em `dir`, criado se preciso, e registra nele um checkout novo do
/// workspace da árvore, com a linha do tempo montada e o índice do que foi escrito.
fn mount(
    tx: &Transaction<'_>,
    timeline: TimelineId,
    dir: &Path,
    now: trama_core::Timestamp,
) -> Result<Checkout, DbError> {
    let mounted = trees::timeline(tx, timeline)?;
    let workspace = tree_workspace(tx, mounted.tree_id)?;
    let tree = trees::load(tx, mounted.tree_id, trees::actor(tx)?)?;
    let files = tree.files(&trees::heads(tx, timeline)?)?;
    let hashes: Vec<ContentHash> = files
        .iter()
        .filter_map(|file| match file.content {
            Content::Binary(hash) => Some(hash),
            _ => None,
        })
        .collect();
    let blobs = trees::blobs(tx, mounted.tree_id, &hashes)?;

    fs::create_dir_all(dir).map_err(|error| write_error(dir, error))?;
    let index = trama_sync::export(dir, &files, &blobs)?;
    let root = dir.to_str().ok_or_else(|| DbError::InvalidDirectory {
        path: dir.to_path_buf(),
        reason: "o caminho não é UTF-8".to_owned(),
    })?;
    let checkout = CheckoutId::new();
    tx.execute(
        "INSERT INTO checkouts (id, workspace_id, root_path, vcs, identity, created_at,
         last_opened_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![
            checkout.as_bytes(),
            workspace.as_bytes(),
            root,
            Vcs::None.as_str(),
            Identity::Marker.as_str(),
            now.as_millis()
        ],
    )?;
    tx.execute(
        "INSERT INTO mounts (checkout_id, timeline_id, created_at) VALUES (?1, ?2, ?3)",
        params![checkout.as_bytes(), timeline.as_bytes(), now.as_millis()],
    )?;
    sync::write_index(tx, checkout, &index, &[])?;
    // Depois da linha do tempo, para o `.trama/.gitignore` dela já estar no lugar.
    let ids = Marker {
        workspace,
        checkout,
    };
    marker::write(dir, ids, Kind::Checkout).map_err(|error| write_error(dir, error))?;
    workspaces::checkout(tx, checkout)
}

impl Db {
    /// Se a linha do tempo pode ser montada em `dir`, sem gravar nada.
    ///
    /// Serve um diretório que não existe ou que está vazio. Não serve um diretório com arquivos,
    /// nem um igual, dentro ou em volta de um checkout de qualquer workspace.
    pub fn mount_availability(
        &self,
        timeline: TimelineId,
        dir: &Path,
    ) -> Result<MountAvailability, DbError> {
        self.read(|tx| {
            trees::timeline(tx, timeline)?;
            Ok(match decide(tx, dir)?.1 {
                Some(reason) => MountAvailability::Unavailable(reason),
                None => MountAvailability::Available,
            })
        })
    }

    /// Monta a linha do tempo em `dir`: cria o diretório, se preciso, registra nele um checkout
    /// novo do workspace da árvore, com marcador próprio, e escreve a linha do tempo no disco.
    ///
    /// Faz o que [`Db::mount_availability`] diz: num diretório que não serve, não grava nada e
    /// devolve o mesmo motivo. Devolve o checkout novo, que passa a sincronizar com a linha do
    /// tempo montada.
    pub fn mount_timeline(
        &mut self,
        timeline: TimelineId,
        dir: &Path,
    ) -> Result<Checkout, DbError> {
        self.write(|tx, clock| {
            trees::timeline(tx, timeline)?;
            match decide(tx, dir)? {
                (_, Some(reason)) => Err(reason.into()),
                (dir, None) => mount(tx, timeline, &dir, clock.now()),
            }
        })
    }
}
