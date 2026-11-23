//! A montagem de uma linha do tempo num diretório novo, que vira outro checkout do workspace, e
//! a consulta que diz antes se o diretório serve.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction};
use trama_core::{Checkout, CheckoutId, Timeline, TimelineId, Timestamp, TreeId, WorkspaceId};
use trama_sync::SyncError;

use crate::marker::{self, Kind, Marker};
use crate::workspaces::{self, NewCheckout, path_text, target_path};
use crate::{ActionAvailability, Db, DbError, sync, trees};

/// Se uma linha do tempo pode ser montada num diretório: disponível quando ele não existe ou está
/// vazio, e a montagem o cria, se preciso, e escreve nele a linha do tempo.
pub type MountAvailability = ActionAvailability<MountUnavailable>;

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
    /// A linha do tempo está arquivada: saiu das vivas, e a compactação a descarta.
    #[error("a linha do tempo {timeline} está arquivada")]
    Archived {
        /// A linha do tempo pedida.
        timeline: TimelineId,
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
/// A linha do tempo arquivada pesa mais que o diretório. Um checkout igual, em volta ou dentro do
/// diretório pesa mais que os arquivos dele: o motivo diz com qual checkout a montagem se
/// misturaria.
fn decide(
    conn: &Connection,
    timeline: &Timeline,
    dir: &Path,
    managed: Option<&Path>,
) -> Result<(PathBuf, Option<MountUnavailable>), DbError> {
    let (dir, exists) = target_path(dir)?;
    if timeline.archived {
        let reason = MountUnavailable::Archived {
            timeline: timeline.id,
        };
        return Ok((dir, Some(reason)));
    }
    let roots = checkout_roots(conn)?;
    if let Some((checkout, _)) = roots.iter().find(|(_, root)| *root == dir) {
        let reason = MountUnavailable::IsCheckout {
            dir: dir.clone(),
            checkout: *checkout,
        };
        return Ok((dir, Some(reason)));
    }
    // A pasta gerenciada dos checkouts isolados ao lado de um workspace fica fora da árvore da
    // raiz, que a deixa de fora como a de qualquer checkout de dentro (K10).
    let inside_managed = managed.is_some_and(|managed| dir.starts_with(managed));
    if let Some((checkout, root)) = roots
        .iter()
        .filter(|(_, root)| !inside_managed && dir.starts_with(root))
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

/// O workspace da árvore: o do checkout onde ela nasceu, que vale também para a árvore de uma
/// revisão git, que não fica montada em checkout nenhum.
fn tree_workspace(conn: &Connection, tree: TreeId) -> Result<WorkspaceId, DbError> {
    let found: Option<Vec<u8>> = conn
        .query_row(
            "SELECT checkouts.workspace_id FROM trees
             JOIN checkouts ON checkouts.id = trees.checkout_id
             WHERE trees.id = ?1",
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

/// Escreve a linha do tempo em `dir`, criado se preciso, e registra nele um checkout novo do
/// workspace da árvore, com a linha do tempo montada e o índice do que foi escrito.
fn mount(
    tx: &Transaction<'_>,
    timeline: TimelineId,
    dir: &Path,
    now: Timestamp,
) -> Result<Checkout, DbError> {
    let mounted = trees::timeline(tx, timeline)?;
    let workspace = tree_workspace(tx, mounted.tree_id)?;
    let tree = trees::load(tx, mounted.tree_id, trees::actor(tx)?)?;
    let heads = trees::heads(tx, timeline)?;
    let files = tree.files(&heads)?;
    let blobs = trees::blobs_of(tx, mounted.tree_id, &files)?;

    let index = write_new_checkout(dir, &files, &blobs)?;
    let checkout = CheckoutId::new();
    let new = NewCheckout {
        id: checkout,
        workspace,
        root: path_text(dir)?,
        common: None,
        workspace_root: false,
    };
    workspaces::insert_checkouts(tx, &[new], now)?;
    trees::insert_mount(tx, checkout, timeline, &heads, now)?;
    sync::write_index(tx, checkout, &index, &[])?;
    // Depois da linha do tempo, para o `.trama/.gitignore` dela já estar no lugar.
    let ids = Marker {
        workspace,
        checkout,
    };
    marker::write(dir, ids, Kind::Checkout).map_err(|error| SyncError::write(dir, error))?;
    workspaces::checkout(tx, checkout)
}

impl Db {
    /// Se a linha do tempo pode ser montada em `dir`, sem gravar nada.
    ///
    /// Serve um diretório que não existe ou que está vazio. Não serve um diretório com arquivos,
    /// nem um igual, dentro ou em volta de um checkout de qualquer workspace. Uma linha do tempo
    /// arquivada não é montada em diretório nenhum.
    pub fn mount_availability(
        &self,
        timeline: TimelineId,
        dir: &Path,
    ) -> Result<MountAvailability, DbError> {
        self.read(|tx| {
            let timeline = trees::timeline(tx, timeline)?;
            Ok(decide(tx, &timeline, dir, None)?.1.into())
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
            let found = trees::timeline(tx, timeline)?;
            match decide(tx, &found, dir, None)? {
                (_, Some(reason)) => Err(reason.into()),
                (dir, None) => mount(tx, timeline, &dir, clock.now()),
            }
        })
    }

    /// Como [`Db::mount_timeline`], para a cópia de um checkout isolado (K10): dentro da pasta
    /// gerenciada `managed`, como a `.trama-wt` de um workspace, a montagem vale mesmo dentro de
    /// um checkout, que deixa a pasta de fora da árvore dele como a de qualquer checkout de
    /// dentro.
    pub fn mount_isolated(
        &mut self,
        timeline: TimelineId,
        dir: &Path,
        managed: &Path,
    ) -> Result<Checkout, DbError> {
        let (managed, _) = target_path(managed)?;
        self.write(|tx, clock| {
            let found = trees::timeline(tx, timeline)?;
            match decide(tx, &found, dir, Some(&managed))? {
                (_, Some(reason)) => Err(reason.into()),
                (dir, None) => mount(tx, timeline, &dir, clock.now()),
            }
        })
    }
}

fn write_new_checkout(
    dir: &Path,
    files: &[trama_sync::File],
    blobs: &std::collections::HashMap<trama_sync::ContentHash, Vec<u8>>,
) -> Result<Vec<trama_sync::IndexEntry>, DbError> {
    fs::create_dir_all(dir).map_err(|error| SyncError::write(dir, error))?;
    let exported = trama_sync::export(dir, &marker::local_paths(), files, &[], blobs)?;
    // O diretório é novo: um arquivo que não pôde ser escrito derruba a montagem.
    if let Some(postponed) = exported.postponed.first() {
        return Err(SyncError::write(&dir.join(&postponed.path), &postponed.reason).into());
    }
    Ok(exported.upserted)
}
