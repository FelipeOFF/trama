//! A montagem de uma linha do tempo num diretório novo, que vira outro checkout do workspace, e
//! a consulta que diz antes se o diretório serve.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use trama_core::{CheckoutId, TimelineId};

use crate::workspaces::target_path;
use crate::{Db, DbError, trees};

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
}
