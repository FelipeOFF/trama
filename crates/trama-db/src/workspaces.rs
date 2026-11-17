//! Abertura de diretórios como workspaces e o registro de checkouts.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{
    Availability, Checkout, CheckoutId, Identity, Timestamp, Vcs, Workspace, WorkspaceId,
};

use crate::marker::{self, Marker};
use crate::{Db, DbError, git};

/// O resultado de abrir um diretório: o workspace, o checkout e os avisos para a pessoa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// O workspace do diretório.
    pub workspace: Workspace,
    /// O checkout que o diretório é.
    pub checkout: Checkout,
    /// O que a pessoa precisa saber sobre a abertura.
    pub warnings: Vec<OpenWarning>,
}

/// Um aviso da abertura de um diretório.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenWarning {
    /// O marcador não pôde ser gravado; o checkout passa a ser reconhecido pelo caminho canônico
    /// e deixa de acompanhar o diretório se ele for movido.
    MarkerNotWritten {
        /// Por que a gravação falhou.
        reason: String,
    },
}

const WORKSPACE_COLUMNS: &str = "id, name, created_at, last_opened_at";
const CHECKOUT_COLUMNS: &str =
    "id, workspace_id, root_path, vcs, git_common_dir, identity, created_at, last_opened_at";

struct RawWorkspace(Vec<u8>, String, i64, i64);

impl RawWorkspace {
    fn into_workspace(self) -> Result<Workspace, DbError> {
        Ok(Workspace {
            id: WorkspaceId::from_bytes(&self.0)?,
            name: self.1,
            created_at: Timestamp::from_millis(self.2),
            last_opened_at: Timestamp::from_millis(self.3),
        })
    }
}

struct RawCheckout {
    id: Vec<u8>,
    workspace_id: Vec<u8>,
    root: String,
    vcs: String,
    git_common_dir: Option<String>,
    identity: String,
    created_at: i64,
    last_opened_at: i64,
}

impl RawCheckout {
    fn into_checkout(self) -> Result<Checkout, DbError> {
        Ok(Checkout {
            id: CheckoutId::from_bytes(&self.id)?,
            workspace_id: WorkspaceId::from_bytes(&self.workspace_id)?,
            root: PathBuf::from(self.root),
            vcs: match self.vcs.as_str() {
                "none" => Vcs::None,
                "git" => Vcs::Git,
                _ => {
                    return Err(DbError::UnknownValue {
                        column: "checkouts.vcs",
                        value: self.vcs,
                    });
                }
            },
            git_common_dir: self.git_common_dir.map(PathBuf::from),
            identity: match self.identity.as_str() {
                "marker" => Identity::Marker,
                "path" => Identity::PathFallback,
                _ => {
                    return Err(DbError::UnknownValue {
                        column: "checkouts.identity",
                        value: self.identity,
                    });
                }
            },
            created_at: Timestamp::from_millis(self.created_at),
            last_opened_at: Timestamp::from_millis(self.last_opened_at),
        })
    }
}

fn read_workspace(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawWorkspace> {
    Ok(RawWorkspace(
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
    ))
}

fn read_checkout(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawCheckout> {
    Ok(RawCheckout {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        root: row.get(2)?,
        vcs: row.get(3)?,
        git_common_dir: row.get(4)?,
        identity: row.get(5)?,
        created_at: row.get(6)?,
        last_opened_at: row.get(7)?,
    })
}

fn vcs_text(vcs: Vcs) -> &'static str {
    match vcs {
        Vcs::None => "none",
        Vcs::Git => "git",
    }
}

fn identity_text(identity: Identity) -> &'static str {
    match identity {
        Identity::Marker => "marker",
        Identity::PathFallback => "path",
    }
}

fn path_text(path: &Path) -> Result<&str, DbError> {
    path.to_str().ok_or_else(|| DbError::InvalidDirectory {
        path: path.to_path_buf(),
        reason: "o caminho não é UTF-8".to_owned(),
    })
}

fn canonical_dir(dir: &Path) -> Result<PathBuf, DbError> {
    let invalid = |reason: String| DbError::InvalidDirectory {
        path: dir.to_path_buf(),
        reason,
    };
    let root = fs::canonicalize(dir).map_err(|error| invalid(error.to_string()))?;
    if !root.is_dir() {
        return Err(invalid("não é um diretório".to_owned()));
    }
    path_text(&root)?;
    Ok(root)
}

fn default_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| root.display().to_string())
}

fn checkout_where(
    tx: &Transaction<'_>,
    condition: &str,
    value: impl rusqlite::ToSql,
) -> Result<Option<Checkout>, DbError> {
    tx.query_row(
        &format!("SELECT {CHECKOUT_COLUMNS} FROM checkouts WHERE {condition}"),
        [value],
        read_checkout,
    )
    .optional()?
    .map(RawCheckout::into_checkout)
    .transpose()
}

/// O checkout que o marcador aponta, se ele ainda é o mesmo diretório.
///
/// No caminho registrado é o mesmo checkout. Em outro caminho, é o checkout movido, a menos que
/// o caminho registrado ainda exista com o mesmo marcador: aí o diretório aberto é uma cópia.
fn recognize(
    tx: &Transaction<'_>,
    root: &Path,
    found: Marker,
) -> Result<Option<Checkout>, DbError> {
    let Some(existing) = checkout_where(tx, "id = ?1", found.checkout.as_bytes())? else {
        return Ok(None);
    };
    if existing.workspace_id != found.workspace {
        return Ok(None);
    }
    if existing.root == root {
        return Ok(Some(existing));
    }
    let original_still_there =
        existing.root.is_dir() && marker::read(&existing.root) == Some(found);
    Ok((!original_still_there).then_some(existing))
}

fn insert_workspace(
    tx: &Transaction<'_>,
    root: &Path,
    now: Timestamp,
) -> Result<WorkspaceId, DbError> {
    let id = WorkspaceId::new();
    tx.execute(
        "INSERT INTO workspaces (id, name, created_at, last_opened_at) VALUES (?1, ?2, ?3, ?3)",
        params![id.as_bytes(), default_name(root), now.as_millis()],
    )?;
    Ok(id)
}

fn workspace_of_common_dir(
    tx: &Transaction<'_>,
    common: &str,
) -> Result<Option<WorkspaceId>, DbError> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT workspace_id FROM checkouts WHERE git_common_dir = ?1
             ORDER BY created_at LIMIT 1",
            [common],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found
        .map(|bytes| WorkspaceId::from_bytes(&bytes))
        .transpose()?)
}

/// Quem o diretório aberto é.
enum Identified {
    /// Um checkout já registrado.
    Known(Checkout),
    /// Um checkout novo, no workspace do repositório git, se ele já tem um.
    New { workspace: Option<WorkspaceId> },
}

/// Reconhece o diretório na ordem da D04: o marcador, depois o git common dir e, como recurso
/// para diretório sem escrita, o caminho canônico de um checkout sem marcador.
fn identify(
    tx: &Transaction<'_>,
    root: &Path,
    root_text: &str,
    found: Option<Marker>,
    common: Option<&str>,
) -> Result<Identified, DbError> {
    if let Some(found) = found
        && let Some(checkout) = recognize(tx, root, found)?
    {
        return Ok(Identified::Known(checkout));
    }
    let workspace = match common {
        Some(common) => workspace_of_common_dir(tx, common)?,
        None => None,
    };
    let by_path = checkout_where(tx, "root_path = ?1 AND identity = 'path'", root_text)?;
    Ok(match by_path {
        Some(checkout) => Identified::Known(checkout),
        None => Identified::New { workspace },
    })
}

impl Db {
    /// Abre um diretório como workspace.
    ///
    /// Qualquer diretório existente serve, com ou sem git e sem remote. O Trama reconhece o
    /// diretório primeiro pelo marcador em `.trama/`, depois pelo git common dir, que junta os
    /// worktrees de um repositório no mesmo workspace. Sem os dois, cria um workspace novo com o
    /// nome da pasta. Quando o diretório não aceita escrita, o checkout fica identificado pelo
    /// caminho canônico e a abertura devolve um aviso; só esse checkout é reconhecido pelo
    /// caminho.
    pub fn open_dir(&mut self, dir: &Path) -> Result<Opened, DbError> {
        let root = canonical_dir(dir)?;
        let root_text = path_text(&root)?.to_owned();
        let common = git::common_dir(&root);
        let common_text = common
            .as_deref()
            .map(path_text)
            .transpose()?
            .map(str::to_owned);
        let vcs = if common.is_some() {
            Vcs::Git
        } else {
            Vcs::None
        };
        let found = marker::read(&root);

        // O marcador e o git são lidos de disco antes; as consultas que decidem a identidade
        // rodam dentro da transação que grava a decisão.
        self.write(|tx, clock| {
            let now = clock.now();
            let identified = identify(tx, &root, &root_text, found, common_text.as_deref())?;
            let (checkout_id, workspace_id) = match identified {
                Identified::Known(checkout) => {
                    tx.execute(
                        "UPDATE checkouts SET root_path = ?2, vcs = ?3, git_common_dir = ?4,
                         last_opened_at = ?5 WHERE id = ?1",
                        params![
                            checkout.id.as_bytes(),
                            root_text,
                            vcs_text(vcs),
                            common_text,
                            now.as_millis()
                        ],
                    )?;
                    (checkout.id, checkout.workspace_id)
                }
                Identified::New { workspace } => {
                    let workspace_id = match workspace {
                        Some(id) => id,
                        None => insert_workspace(tx, &root, now)?,
                    };
                    let checkout_id = CheckoutId::new();
                    tx.execute(
                        "INSERT INTO checkouts (id, workspace_id, root_path, vcs, git_common_dir,
                         identity, created_at, last_opened_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, 'marker', ?6, ?6)",
                        params![
                            checkout_id.as_bytes(),
                            workspace_id.as_bytes(),
                            root_text,
                            vcs_text(vcs),
                            common_text,
                            now.as_millis()
                        ],
                    )?;
                    (checkout_id, workspace_id)
                }
            };
            tx.execute(
                "UPDATE workspaces SET last_opened_at = ?2 WHERE id = ?1",
                params![workspace_id.as_bytes(), now.as_millis()],
            )?;

            let wanted = Marker {
                workspace: workspace_id,
                checkout: checkout_id,
            };
            let mut warnings = Vec::new();
            let identity = if found == Some(wanted) {
                Identity::Marker
            } else {
                match marker::write(&root, wanted) {
                    Ok(()) => Identity::Marker,
                    Err(error) => {
                        warnings.push(OpenWarning::MarkerNotWritten {
                            reason: error.to_string(),
                        });
                        Identity::PathFallback
                    }
                }
            };
            tx.execute(
                "UPDATE checkouts SET identity = ?2 WHERE id = ?1",
                params![checkout_id.as_bytes(), identity_text(identity)],
            )?;

            let workspace = tx
                .query_row(
                    &format!("SELECT {WORKSPACE_COLUMNS} FROM workspaces WHERE id = ?1"),
                    [workspace_id.as_bytes()],
                    read_workspace,
                )?
                .into_workspace()?;
            let checkout = checkout_where(tx, "id = ?1", checkout_id.as_bytes())?.ok_or(
                DbError::NotFound {
                    entity: "checkout",
                    id: checkout_id.to_string(),
                },
            )?;
            Ok(Opened {
                workspace,
                checkout,
                warnings,
            })
        })
    }

    /// Os workspaces, do último aberto para o mais antigo.
    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, DbError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {WORKSPACE_COLUMNS} FROM workspaces
             ORDER BY last_opened_at DESC, created_at DESC, id"
        ))?;
        let rows = statement.query_map([], read_workspace)?;
        rows.map(|row| row?.into_workspace()).collect()
    }

    /// Um workspace pelo id.
    pub fn workspace(&self, id: WorkspaceId) -> Result<Workspace, DbError> {
        self.conn
            .query_row(
                &format!("SELECT {WORKSPACE_COLUMNS} FROM workspaces WHERE id = ?1"),
                [id.as_bytes()],
                read_workspace,
            )
            .optional()?
            .ok_or_else(|| DbError::NotFound {
                entity: "workspace",
                id: id.to_string(),
            })?
            .into_workspace()
    }

    /// Renomeia um workspace; o nome não pode ficar vazio.
    pub fn rename_workspace(&mut self, id: WorkspaceId, name: &str) -> Result<Workspace, DbError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(DbError::EmptyName);
        }
        let changed = self.write(|tx, _clock| {
            Ok(tx.execute(
                "UPDATE workspaces SET name = ?2 WHERE id = ?1",
                params![id.as_bytes(), name],
            )?)
        })?;
        if changed == 0 {
            return Err(DbError::NotFound {
                entity: "workspace",
                id: id.to_string(),
            });
        }
        self.workspace(id)
    }

    /// Os checkouts de um workspace, do mais antigo para o mais novo.
    pub fn checkouts(&self, workspace: WorkspaceId) -> Result<Vec<Checkout>, DbError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {CHECKOUT_COLUMNS} FROM checkouts WHERE workspace_id = ?1
             ORDER BY created_at, id"
        ))?;
        let rows = statement.query_map([workspace.as_bytes()], read_checkout)?;
        rows.map(|row| row?.into_checkout()).collect()
    }

    /// Se o caminho registrado do checkout ainda existe.
    pub fn checkout_availability(&self, id: CheckoutId) -> Result<Availability, DbError> {
        let root: Option<String> = self
            .conn
            .query_row(
                "SELECT root_path FROM checkouts WHERE id = ?1",
                [id.as_bytes()],
                |row| row.get(0),
            )
            .optional()?;
        let root = root.ok_or_else(|| DbError::NotFound {
            entity: "checkout",
            id: id.to_string(),
        })?;
        Ok(if Path::new(&root).is_dir() {
            Availability::Available
        } else {
            Availability::Unavailable
        })
    }
}
