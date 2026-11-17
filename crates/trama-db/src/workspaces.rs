//! A ação "abrir ou criar workspace", a consulta de disponibilidade dela e o registro de
//! checkouts.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{
    Availability, Checkout, CheckoutId, Identity, RepositoryId, Timestamp, Vcs, Workspace,
    WorkspaceId,
};

use crate::adoption::{self, Stray};
use crate::marker::{self, Found, Kind, Marker};
use crate::repositories::{self, ListedRepository};
use crate::stored::parse;
use crate::{Db, DbError, git, search};

/// O resultado da ação "abrir ou criar workspace": o workspace, o checkout aberto, os
/// repositórios do workspace e os avisos para a pessoa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// O workspace aberto.
    pub workspace: Workspace,
    /// O checkout aberto.
    pub checkout: Checkout,
    /// Os repositórios do workspace, cada um com a disponibilidade da pasta.
    pub repositories: Vec<ListedRepository>,
    /// O que a pessoa precisa saber sobre a abertura.
    pub warnings: Vec<OpenWarning>,
}

/// O que a ação "abrir ou criar workspace" vai fazer num diretório.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceAvailability {
    /// O diretório é um checkout de um workspace, entra num pelo git common dir ou é um
    /// repositório interno dele que a busca ainda não registrou: a ação abre esse workspace, com o
    /// checkout do diretório.
    Open {
        /// O workspace do diretório.
        workspace: WorkspaceId,
    },
    /// O diretório fica dentro de um checkout de um workspace e não é um checkout: a ação abre
    /// esse workspace no checkout que contém o diretório, o mais próximo dele.
    OpenEnclosing {
        /// O workspace de cima.
        workspace: WorkspaceId,
        /// A raiz do checkout que contém o diretório.
        checkout_root: PathBuf,
    },
    /// O diretório não pertence a nenhum workspace: a ação cria o diretório, se ele não existe,
    /// e um workspace com raiz nele.
    Create,
    /// A ação não vale para o diretório; quem a mostra a desabilita com o motivo.
    Unavailable(WorkspaceUnavailable),
}

/// Por que a ação "abrir ou criar workspace" não vale para um diretório.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorkspaceUnavailable {
    /// O diretório fica dentro de um repositório git que não pertence a nenhum workspace, sem
    /// ser ele mesmo um repositório; a raiz do repositório é que pode virar workspace.
    #[error(
        "{dir} fica dentro do repositório git em {repository_root}, que não pertence a nenhum \
         workspace; abra a raiz do repositório"
    )]
    InsideRepository {
        /// O diretório pedido.
        dir: PathBuf,
        /// A raiz do repositório que contém o diretório.
        repository_root: PathBuf,
    },
    /// O diretório ainda não existe e fica dentro de um workspace: criar um workspace nele o
    /// deixaria dentro de outro.
    #[error(
        "{dir} fica dentro do workspace com o checkout em {checkout_root}; um workspace não pode \
         ser criado dentro de outro"
    )]
    InsideWorkspace {
        /// O diretório pedido.
        dir: PathBuf,
        /// O workspace que contém o diretório.
        workspace: WorkspaceId,
        /// A raiz do checkout desse workspace que contém o diretório.
        checkout_root: PathBuf,
    },
}

/// Um aviso da abertura de um diretório.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenWarning {
    /// O marcador não pôde ser gravado; o checkout passa a ser reconhecido pelo caminho canônico
    /// e deixa de acompanhar o diretório se ele for movido.
    MarkerNotWritten {
        /// A raiz do checkout sem marcador.
        dir: PathBuf,
        /// Por que a gravação falhou.
        reason: String,
    },
}

/// O resultado da busca de repositórios: os repositórios do workspace e os avisos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositorySearch {
    /// Os repositórios do workspace, cada um com a disponibilidade da pasta.
    pub repositories: Vec<ListedRepository>,
    /// O que a pessoa precisa saber sobre os checkouts dos repositórios encontrados.
    pub warnings: Vec<OpenWarning>,
}

const WORKSPACE_COLUMNS: &str = "id, name, created_at, last_opened_at";
const CHECKOUT_COLUMNS: &str = "id, workspace_id, root_path, vcs, git_common_dir, repository_id, \
     identity, created_at, last_opened_at";

struct RawWorkspace {
    id: Vec<u8>,
    name: String,
    created_at: i64,
    last_opened_at: i64,
}

impl RawWorkspace {
    fn into_workspace(self) -> Result<Workspace, DbError> {
        Ok(Workspace {
            id: WorkspaceId::from_bytes(&self.id)?,
            name: self.name,
            created_at: Timestamp::from_millis(self.created_at),
            last_opened_at: Timestamp::from_millis(self.last_opened_at),
        })
    }
}

struct RawCheckout {
    id: Vec<u8>,
    workspace_id: Vec<u8>,
    root: String,
    vcs: String,
    git_common_dir: Option<String>,
    repository_id: Option<Vec<u8>>,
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
            vcs: parse("checkouts.vcs", &self.vcs)?,
            git_common_dir: self.git_common_dir.map(PathBuf::from),
            repository_id: self
                .repository_id
                .map(|bytes| RepositoryId::from_bytes(&bytes))
                .transpose()?,
            identity: parse("checkouts.identity", &self.identity)?,
            created_at: Timestamp::from_millis(self.created_at),
            last_opened_at: Timestamp::from_millis(self.last_opened_at),
        })
    }
}

fn read_workspace(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawWorkspace> {
    Ok(RawWorkspace {
        id: row.get(0)?,
        name: row.get(1)?,
        created_at: row.get(2)?,
        last_opened_at: row.get(3)?,
    })
}

fn load_workspace(conn: &rusqlite::Connection, id: WorkspaceId) -> Result<Workspace, DbError> {
    conn.query_row(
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

/// Se o caminho registrado do checkout ainda existe.
pub(crate) fn availability_of(
    conn: &rusqlite::Connection,
    id: CheckoutId,
) -> Result<Availability, DbError> {
    let root: Option<String> = conn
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

fn read_checkout(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawCheckout> {
    Ok(RawCheckout {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        root: row.get(2)?,
        vcs: row.get(3)?,
        git_common_dir: row.get(4)?,
        repository_id: row.get(5)?,
        identity: row.get(6)?,
        created_at: row.get(7)?,
        last_opened_at: row.get(8)?,
    })
}

pub(crate) fn path_text(path: &Path) -> Result<&str, DbError> {
    path.to_str().ok_or_else(|| DbError::InvalidDirectory {
        path: path.to_path_buf(),
        reason: "o caminho não é UTF-8".to_owned(),
    })
}

/// O caminho canônico de `dir`, exista ele ou não, e se ele já existe.
///
/// O ancestral mais próximo que existe é canonicalizado, e os trechos que ainda não existem são
/// acrescentados como vieram.
pub(crate) fn target_path(dir: &Path) -> Result<(PathBuf, bool), DbError> {
    let invalid = |reason: String| DbError::InvalidDirectory {
        path: dir.to_path_buf(),
        reason,
    };
    let absolute = std::path::absolute(dir).map_err(|error| invalid(error.to_string()))?;
    let mut missing = Vec::new();
    let mut existing = absolute.as_path();
    let canonical = loop {
        match fs::canonicalize(existing) {
            Ok(canonical) => break canonical,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match (existing.parent(), existing.file_name()) {
                    (Some(parent), Some(name)) => {
                        missing.push(name.to_owned());
                        existing = parent;
                    }
                    _ => return Err(invalid("o caminho não leva a um diretório".to_owned())),
                }
            }
            Err(error) => return Err(invalid(error.to_string())),
        }
    };
    if !canonical.is_dir() {
        return Err(invalid("não é um diretório".to_owned()));
    }
    let exists = missing.is_empty();
    let target = missing
        .into_iter()
        .rev()
        .fold(canonical, |path, name| path.join(name));
    path_text(&target)?;
    Ok((target, exists))
}

/// O que o disco diz de um diretório: o marcador em `.trama/` e o git common dir.
struct Seen {
    root: PathBuf,
    text: String,
    marker: Option<Found>,
    common: Option<String>,
}

impl Seen {
    /// Lê o marcador e o git de `root`; um diretório que não existe não tem nenhum dos dois.
    fn of(root: PathBuf) -> Result<Seen, DbError> {
        let text = path_text(&root)?.to_owned();
        let common = git::common_dir(&root)
            .as_deref()
            .map(path_text)
            .transpose()?
            .map(str::to_owned);
        let marker = marker::read(&root);
        Ok(Seen {
            root,
            text,
            marker,
            common,
        })
    }

    /// Os ids do marcador, se o diretório tem um.
    fn ids(&self) -> Option<Marker> {
        self.marker.map(|found| found.marker)
    }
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

/// O checkout pelo id.
pub(crate) fn checkout(conn: &rusqlite::Connection, id: CheckoutId) -> Result<Checkout, DbError> {
    conn.query_row(
        &format!("SELECT {CHECKOUT_COLUMNS} FROM checkouts WHERE id = ?1"),
        [id.as_bytes()],
        read_checkout,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound {
        entity: "checkout",
        id: id.to_string(),
    })?
    .into_checkout()
}

/// O checkout que o marcador aponta, se ele ainda é o mesmo diretório.
///
/// No caminho registrado é o mesmo checkout. Em outro caminho, é o checkout movido, a menos que
/// o caminho registrado ainda exista com o mesmo marcador: aí o diretório aberto é uma cópia. O
/// workspace do marcador pode ser o antigo de um checkout adotado por outro workspace; o checkout
/// vale, e a abertura regrava o marcador.
fn recognize(
    tx: &Transaction<'_>,
    root: &Path,
    found: Marker,
) -> Result<Option<Checkout>, DbError> {
    let Some(existing) = checkout_where(tx, "id = ?1", found.checkout.as_bytes())? else {
        return Ok(None);
    };
    if existing.root == root {
        return Ok(Some(existing));
    }
    let original_still_there = existing.root.is_dir()
        && marker::read(&existing.root).map(|still| still.marker) == Some(found);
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
fn identify(tx: &Transaction<'_>, seen: &Seen) -> Result<Identified, DbError> {
    if let Some(found) = seen.ids()
        && let Some(checkout) = recognize(tx, &seen.root, found)?
    {
        return Ok(Identified::Known(checkout));
    }
    let workspace = match &seen.common {
        Some(common) => workspace_of_common_dir(tx, common)?,
        None => None,
    };
    let by_path = checkout_where(tx, "root_path = ?1 AND identity = 'path'", &seen.text)?;
    Ok(match by_path {
        Some(checkout) => Identified::Known(checkout),
        None => Identified::New { workspace },
    })
}

/// O tipo do marcador do checkout: de workspace na raiz dele, de checkout nos outros.
fn marker_kind(tx: &Transaction<'_>, checkout: CheckoutId) -> Result<Kind, DbError> {
    let root: bool = tx.query_row(
        "SELECT workspace_root FROM checkouts WHERE id = ?1",
        [checkout.as_bytes()],
        |row| row.get(0),
    )?;
    Ok(if root {
        Kind::Workspace
    } else {
        Kind::Checkout
    })
}

/// O diretório que a ação recebe e os ancestrais dele, vistos no disco antes da transação que
/// decide o que fazer.
struct Probe {
    target: Seen,
    exists: bool,
    /// Do pai do diretório até a raiz do sistema de arquivos.
    ancestors: Vec<Seen>,
}

impl Probe {
    fn of(dir: &Path) -> Result<Probe, DbError> {
        let (target, exists) = target_path(dir)?;
        let ancestors = target
            .ancestors()
            .skip(1)
            .map(|ancestor| Seen::of(ancestor.to_path_buf()))
            .collect::<Result<_, _>>()?;
        Ok(Probe {
            target: Seen::of(target)?,
            exists,
            ancestors,
        })
    }
}

/// O workspace a que o diretório visto pertence, pela mesma identificação da abertura.
fn workspace_of(tx: &Transaction<'_>, seen: &Seen) -> Result<Option<WorkspaceId>, DbError> {
    Ok(match identify(tx, seen)? {
        Identified::Known(checkout) => Some(checkout.workspace_id),
        Identified::New { workspace } => workspace,
    })
}

/// Se `target` é um repositório interno do workspace que tem a raiz em `ancestor`: a busca de
/// repositórios a partir dessa raiz o encontra.
fn found_from_root(tx: &Transaction<'_>, ancestor: &Seen, target: &Seen) -> Result<bool, DbError> {
    if target.common.is_none() {
        return Ok(false);
    }
    let Identified::Known(checkout) = identify(tx, ancestor)? else {
        return Ok(false);
    };
    Ok(marker_kind(tx, checkout.id)? == Kind::Workspace
        && search::finds(&ancestor.root, &target.root))
}

/// O que a ação vai fazer no diretório e qual diretório ela abre como checkout; a consulta e a
/// ação decidem pela mesma função.
fn decide<'p>(
    tx: &Transaction<'_>,
    probe: &'p Probe,
) -> Result<(WorkspaceAvailability, &'p Seen), DbError> {
    if probe.exists
        && let Some(workspace) = workspace_of(tx, &probe.target)?
    {
        return Ok((WorkspaceAvailability::Open { workspace }, &probe.target));
    }
    // O repositório mais próximo que contém o diretório, quando ele mesmo não é um.
    let mut repository = None;
    for ancestor in &probe.ancestors {
        if let Some(workspace) = workspace_of(tx, ancestor)? {
            // Um repositório interno ainda não registrado entra no workspace como os outros.
            if probe.exists && found_from_root(tx, ancestor, &probe.target)? {
                return Ok((WorkspaceAvailability::Open { workspace }, &probe.target));
            }
            let checkout_root = ancestor.root.clone();
            let availability = if probe.exists {
                WorkspaceAvailability::OpenEnclosing {
                    workspace,
                    checkout_root,
                }
            } else {
                WorkspaceAvailability::Unavailable(WorkspaceUnavailable::InsideWorkspace {
                    dir: probe.target.root.clone(),
                    workspace,
                    checkout_root,
                })
            };
            return Ok((availability, ancestor));
        }
        if repository.is_none() && probe.target.common.is_none() && ancestor.common.is_some() {
            repository = Some(ancestor);
        }
    }
    let availability = match repository {
        Some(repository) => {
            WorkspaceAvailability::Unavailable(WorkspaceUnavailable::InsideRepository {
                dir: probe.target.root.clone(),
                repository_root: repository.root.clone(),
            })
        }
        None => WorkspaceAvailability::Create,
    };
    Ok((availability, &probe.target))
}

fn vcs_of(seen: &Seen) -> Vcs {
    if seen.common.is_some() {
        Vcs::Git
    } else {
        Vcs::None
    }
}

/// Atualiza o checkout reconhecido com o que o disco diz dele agora; `opened_at` marca uma
/// abertura.
fn update_checkout(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    seen: &Seen,
    opened_at: Option<Timestamp>,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE checkouts SET root_path = ?2, vcs = ?3, git_common_dir = ?4,
         last_opened_at = coalesce(?5, last_opened_at) WHERE id = ?1",
        params![
            checkout.as_bytes(),
            seen.text,
            vcs_of(seen).as_str(),
            seen.common,
            opened_at.map(Timestamp::as_millis)
        ],
    )?;
    Ok(())
}

fn insert_checkout(
    tx: &Transaction<'_>,
    workspace: WorkspaceId,
    seen: &Seen,
    workspace_root: bool,
    now: Timestamp,
) -> Result<CheckoutId, DbError> {
    let id = CheckoutId::new();
    tx.execute(
        "INSERT INTO checkouts (id, workspace_id, root_path, vcs, git_common_dir,
         identity, workspace_root, created_at, last_opened_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'marker', ?6, ?7, ?7)",
        params![
            id.as_bytes(),
            workspace.as_bytes(),
            seen.text,
            vcs_of(seen).as_str(),
            seen.common,
            workspace_root,
            now.as_millis()
        ],
    )?;
    Ok(id)
}

/// Grava o marcador do checkout no diretório visto e registra como o checkout é reconhecido.
///
/// Quando o diretório não aceita escrita, o checkout fica identificado pelo caminho canônico e
/// volta um aviso.
fn mark(
    tx: &Transaction<'_>,
    seen: &Seen,
    workspace: WorkspaceId,
    checkout: CheckoutId,
) -> Result<Option<OpenWarning>, DbError> {
    let kind = marker_kind(tx, checkout)?;
    let wanted = Found {
        marker: Marker {
            workspace,
            checkout,
        },
        kind: Some(kind),
    };
    let mut warning = None;
    let identity = if seen.marker == Some(wanted) {
        Identity::Marker
    } else {
        match marker::write(&seen.root, wanted.marker, kind) {
            Ok(()) => Identity::Marker,
            // Um marcador com os mesmos ids, como o do M1, continua reconhecendo o checkout
            // mesmo sem poder ser regravado no formato novo.
            Err(_) if seen.ids() == Some(wanted.marker) => Identity::Marker,
            Err(error) => {
                warning = Some(OpenWarning::MarkerNotWritten {
                    dir: seen.root.clone(),
                    reason: error.to_string(),
                });
                Identity::PathFallback
            }
        }
    };
    tx.execute(
        "UPDATE checkouts SET identity = ?2 WHERE id = ?1",
        params![checkout.as_bytes(), identity.as_str()],
    )?;
    Ok(warning)
}

/// Abre o diretório visto como checkout e grava o marcador nele; devolve o workspace, o checkout
/// e os avisos. `decided` é o workspace que a decisão escolheu para um diretório que ainda não é
/// checkout, como um repositório interno que a busca ainda não registrou.
///
/// O Trama reconhece o diretório primeiro pelo marcador em `.trama/`, depois pelo git common dir,
/// que junta os worktrees de um repositório no mesmo workspace. Sem os dois, cria um workspace
/// novo com o nome da pasta, e o diretório vira a raiz dele. Quando o diretório não aceita
/// escrita, o checkout fica identificado pelo caminho canônico e a abertura devolve um aviso; só
/// esse checkout é reconhecido pelo caminho.
///
/// Um diretório com `.git` direto nele entra no repositório do workspace com o mesmo git common
/// dir; sem esse repositório, a pasta é registrada como um, com o caminho relativo à raiz do
/// workspace.
fn open_checkout(
    tx: &Transaction<'_>,
    now: Timestamp,
    seen: &Seen,
    decided: Option<WorkspaceId>,
) -> Result<(WorkspaceId, CheckoutId, Vec<OpenWarning>), DbError> {
    let (workspace, checkout) = match (identify(tx, seen)?, decided) {
        (Identified::Known(checkout), _) => {
            update_checkout(tx, checkout.id, seen, Some(now))?;
            (checkout.workspace_id, checkout.id)
        }
        (
            Identified::New {
                workspace: Some(workspace),
            },
            _,
        )
        | (Identified::New { workspace: None }, Some(workspace)) => {
            (workspace, insert_checkout(tx, workspace, seen, false, now)?)
        }
        // O checkout que cria o workspace é a raiz dele.
        (Identified::New { workspace: None }, None) => {
            let workspace = insert_workspace(tx, &seen.root, now)?;
            (workspace, insert_checkout(tx, workspace, seen, true, now)?)
        }
    };
    tx.execute(
        "UPDATE workspaces SET last_opened_at = ?2 WHERE id = ?1",
        params![workspace.as_bytes(), now.as_millis()],
    )?;
    repositories::link(
        tx,
        checkout,
        workspace,
        &seen.root,
        seen.common.as_deref(),
        now,
    )?;
    let warnings = mark(tx, seen, workspace, checkout)?.into_iter().collect();
    Ok((workspace, checkout, warnings))
}

/// Registra no workspace as pastas que a busca encontrou dentro da raiz e devolve os avisos.
///
/// Cada pasta vira um checkout do workspace com o próprio marcador, reconhecido como na abertura,
/// e entra no repositório dela. Uma pasta que pertence a outro workspace, pelo marcador ou pelo
/// git common dir, é adotada como [`adoption::adopt`] diz: o repositório dela vem para este
/// workspace, com os checkouts e as threads; quando não é adotada, fica onde está.
fn register(
    tx: &Transaction<'_>,
    now: Timestamp,
    workspace: WorkspaceId,
    root: &Path,
    found: &[Seen],
) -> Result<Vec<OpenWarning>, DbError> {
    let mut warnings = Vec::new();
    let mut repositories = Vec::new();
    for seen in found {
        let (owner, known) = match identify(tx, seen)? {
            Identified::Known(checkout) => (Some(checkout.workspace_id), Some(checkout.id)),
            Identified::New { workspace: owner } => (owner, None),
        };
        if let Some(from) = owner.filter(|&owner| owner != workspace) {
            let Ok(path) = seen.root.strip_prefix(root) else {
                continue;
            };
            let stray = Stray {
                from,
                checkout: known,
                common: seen.common.as_deref(),
                path,
            };
            if !adoption::adopt(tx, now, workspace, &stray)? {
                continue;
            }
        }
        let checkout = match known {
            Some(checkout) => {
                update_checkout(tx, checkout, seen, None)?;
                checkout
            }
            None => insert_checkout(tx, workspace, seen, false, now)?,
        };
        let repository = repositories::link(
            tx,
            checkout,
            workspace,
            &seen.root,
            seen.common.as_deref(),
            now,
        )?;
        if let (Some(repository), Ok(path)) = (repository, seen.root.strip_prefix(root)) {
            repositories.push((repository, path.to_owned()));
        }
        warnings.extend(mark(tx, seen, workspace, checkout)?);
    }
    repositories::follow(tx, workspace, &repositories)?;
    Ok(warnings)
}

impl Db {
    /// O que a ação "abrir ou criar workspace" vai fazer em `dir`, sem gravar nada.
    pub fn workspace_availability(&self, dir: &Path) -> Result<WorkspaceAvailability, DbError> {
        let probe = Probe::of(dir)?;
        self.read(|tx| Ok(decide(tx, &probe)?.0))
    }

    /// A ação "abrir ou criar workspace": a porta de entrada para a pessoa trabalhar num
    /// diretório.
    ///
    /// Faz o que [`Db::workspace_availability`] diz. Num diretório que não existe, cria o
    /// diretório e um workspace com raiz nele. Depois procura os repositórios do workspace, como
    /// [`Db::search_repositories`], numa transação própria: a busca percorre o disco sem segurar
    /// a escrita do banco.
    pub fn open_workspace(&mut self, dir: &Path) -> Result<Opened, DbError> {
        // O marcador e o git são lidos de disco antes; as consultas que decidem o que fazer rodam
        // dentro da transação que grava a decisão.
        let probe = Probe::of(dir)?;
        let (workspace, checkout, mut warnings) =
            self.write(|tx, clock| match decide(tx, &probe)? {
                (
                    WorkspaceAvailability::Open { workspace }
                    | WorkspaceAvailability::OpenEnclosing { workspace, .. },
                    seen,
                ) => open_checkout(tx, clock.now(), seen, Some(workspace)),
                (WorkspaceAvailability::Unavailable(reason), _) => Err(reason.into()),
                (WorkspaceAvailability::Create, _) => {
                    if !probe.exists {
                        fs::create_dir_all(&probe.target.root).map_err(|error| {
                            DbError::InvalidDirectory {
                                path: probe.target.root.clone(),
                                reason: error.to_string(),
                            }
                        })?;
                    }
                    open_checkout(tx, clock.now(), &probe.target, None)
                }
            })?;
        warnings.extend(self.search(workspace)?);
        self.read(|tx| {
            Ok(Opened {
                workspace: load_workspace(tx, workspace)?,
                checkout: checkout_where(tx, "id = ?1", checkout.as_bytes())?.ok_or(
                    DbError::NotFound {
                        entity: "checkout",
                        id: checkout.to_string(),
                    },
                )?,
                repositories: repositories::listed(tx, workspace)?,
                warnings,
            })
        })
    }

    /// A busca de repositórios: procura de novo os repositórios internos do workspace, como a
    /// abertura faz, e devolve os repositórios dele.
    ///
    /// Toda pasta com `.git` direto nela dentro da raiz do workspace vira um repositório dele,
    /// com checkout e marcador próprios, a menos que fique dentro de outro repositório interno,
    /// seja um submódulo do repositório da raiz ou fique numa pasta oculta. Um repositório
    /// registrado cuja pasta sumiu continua na lista, indisponível. Um repositório encontrado que
    /// tinha workspace próprio é adotado, com os checkouts e as threads, e o workspace antigo,
    /// vazio, deixa de existir.
    pub fn search_repositories(
        &mut self,
        workspace: WorkspaceId,
    ) -> Result<RepositorySearch, DbError> {
        let warnings = self.search(workspace)?;
        Ok(RepositorySearch {
            repositories: self.repositories(workspace)?,
            warnings,
        })
    }

    /// Procura no disco os repositórios internos do workspace e os registra.
    fn search(&mut self, workspace: WorkspaceId) -> Result<Vec<OpenWarning>, DbError> {
        let root = self.read(|tx| {
            load_workspace(tx, workspace)?;
            repositories::workspace_root(tx, workspace)
        })?;
        let Some(root) = root else {
            return Ok(Vec::new());
        };
        // A busca lê o disco fora da transação; o registro reconhece cada pasta dentro dela.
        let found: Vec<Seen> = search::inner_repositories(&root)
            .into_iter()
            .filter_map(|folder| Seen::of(folder).ok())
            .collect();
        self.write(|tx, clock| register(tx, clock.now(), workspace, &root, &found))
    }

    /// O nome do M1 para [`Db::open_workspace`].
    pub fn open_dir(&mut self, dir: &Path) -> Result<Opened, DbError> {
        self.open_workspace(dir)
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
        load_workspace(&self.conn, id)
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
        availability_of(&self.conn, id)
    }
}
