//! A ação "abrir ou criar workspace", a consulta de disponibilidade dela e o registro de
//! checkouts.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use trama_core::{
    Availability, Checkout, CheckoutId, Identity, RepositoryId, Timestamp, Vcs, Workspace,
    WorkspaceId,
};

use crate::adoption::{self, Stray};
use crate::marker::{self, Found, Kind, Marker};
use crate::repositories::{self, Linking, ListedRepository};
use crate::stored::parse;
use crate::{Db, DbError, batch, git, search};

pub fn list_workspaces(conn: &rusqlite::Connection) -> Result<Vec<Workspace>, DbError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {WORKSPACE_COLUMNS} FROM workspaces
         WHERE id NOT IN (SELECT workspace_id FROM no_project_workspaces)
         ORDER BY last_opened_at DESC, created_at DESC, id"
    ))?;
    let rows = statement.query_map([], read_workspace)?;
    rows.map(|row| row?.into_workspace()).collect()
}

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

const WORKSPACE_COLUMNS: &str = "id, name, created_at, last_opened_at, kind";
const CHECKOUT_COLUMNS: &str = "id, workspace_id, root_path, vcs, git_common_dir, repository_id, \
     identity, created_at, last_opened_at";

struct RawWorkspace {
    id: Vec<u8>,
    name: String,
    created_at: i64,
    last_opened_at: i64,
    kind: String,
}

impl RawWorkspace {
    fn into_workspace(self) -> Result<Workspace, DbError> {
        Ok(Workspace {
            id: WorkspaceId::from_bytes(&self.id)?,
            name: self.name,
            created_at: Timestamp::from_millis(self.created_at),
            last_opened_at: Timestamp::from_millis(self.last_opened_at),
            kind: parse("workspaces.kind", &self.kind)?,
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
        kind: row.get(4)?,
    })
}

pub fn load_workspace(conn: &rusqlite::Connection, id: WorkspaceId) -> Result<Workspace, DbError> {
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
pub fn availability_of(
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

pub fn path_text(path: &Path) -> Result<&str, DbError> {
    path.to_str().ok_or_else(|| DbError::InvalidDirectory {
        path: path.to_path_buf(),
        reason: "o caminho não é UTF-8".to_owned(),
    })
}

/// O caminho canônico de `dir`, exista ele ou não, e se ele já existe.
///
/// O ancestral mais próximo que existe é canonicalizado, e os trechos que ainda não existem são
/// acrescentados como vieram.
pub fn target_path(dir: &Path) -> Result<(PathBuf, bool), DbError> {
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
pub struct Seen {
    pub root: PathBuf,
    /// A raiz em UTF-8, como fica gravada.
    pub root_text: String,
    marker: Option<Found>,
    /// O git common dir, quando o diretório tem `.git` direto nele.
    pub git_common_dir: Option<String>,
}

impl Seen {
    /// Lê o marcador e o git de `root`; um diretório que não existe não tem nenhum dos dois.
    pub fn of(root: PathBuf) -> Result<Self, DbError> {
        let root_text = path_text(&root)?.to_owned();
        let git_common_dir = git::common_dir(&root)
            .as_deref()
            .map(path_text)
            .transpose()?
            .map(str::to_owned);
        let marker = marker::read(&root);
        Ok(Self {
            root,
            root_text,
            marker,
            git_common_dir,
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

/// O checkout pelo id.
pub fn checkout(conn: &rusqlite::Connection, id: CheckoutId) -> Result<Checkout, DbError> {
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

/// Um checkout registrado, como a identificação o lê.
#[derive(Clone)]
pub struct Known {
    pub checkout: Checkout,
    /// Se o checkout é a raiz do workspace dele, com marcador de workspace.
    pub workspace_root: bool,
}

/// Quem o diretório aberto é.
#[derive(Clone)]
pub enum Identified {
    /// Um checkout já registrado.
    Known(Known),
    /// Um checkout novo, no workspace do repositório git, se ele já tem um.
    New { workspace: Option<WorkspaceId> },
}

impl Identified {
    /// O workspace a que o diretório pertence, se pertence a um.
    const fn owner(&self) -> Option<WorkspaceId> {
        match self {
            Self::Known(known) => Some(known.checkout.workspace_id),
            Self::New { workspace } => *workspace,
        }
    }
}

/// Os checkouts que podem reconhecer os diretórios vistos: pelo id do marcador, pelo git common
/// dir ou pelo caminho canônico. Uma consulta por critério, e não por diretório; do mais antigo
/// para o mais novo.
fn candidates(conn: &rusqlite::Connection, seen: &[&Seen]) -> Result<Vec<Known>, DbError> {
    let ids: Vec<CheckoutId> = seen
        .iter()
        .filter_map(|seen| seen.ids())
        .map(|marker| marker.checkout)
        .collect();
    let by_id: Vec<&dyn ToSql> = ids.iter().map(|id| id.as_bytes() as &dyn ToSql).collect();
    let by_common: Vec<&dyn ToSql> = seen
        .iter()
        .filter_map(|seen| seen.git_common_dir.as_ref())
        .map(|common| common as &dyn ToSql)
        .collect();
    let by_path: Vec<&dyn ToSql> = seen
        .iter()
        .map(|seen| &seen.root_text as &dyn ToSql)
        .collect();
    let mut found: HashMap<CheckoutId, Known> = HashMap::new();
    for (condition, values) in [
        ("id IN ({list})", by_id),
        ("git_common_dir IN ({list})", by_common),
        ("identity = 'path' AND root_path IN ({list})", by_path),
    ] {
        let rows = batch::select(
            conn,
            &format!("SELECT {CHECKOUT_COLUMNS}, workspace_root FROM checkouts WHERE {condition}"),
            &[],
            &values,
            |row| Ok((read_checkout(row)?, row.get::<_, bool>(9)?)),
        )?;
        for (raw, workspace_root) in rows {
            let checkout = raw.into_checkout()?;
            found.insert(
                checkout.id,
                Known {
                    checkout,
                    workspace_root,
                },
            );
        }
    }
    let mut found: Vec<Known> = found.into_values().collect();
    found.sort_by_key(|known| (known.checkout.created_at, known.checkout.id));
    Ok(found)
}

/// Se o checkout que o marcador aponta ainda é o diretório em `root`.
///
/// No caminho registrado é o mesmo checkout. Em outro caminho, é o checkout movido, a menos que
/// o caminho registrado ainda exista com o mesmo marcador: aí o diretório aberto é uma cópia. O
/// workspace do marcador pode ser o antigo de um checkout adotado por outro workspace; o checkout
/// vale, e a abertura regrava o marcador.
fn recognizes(existing: &Checkout, root: &Path, found: Marker) -> bool {
    existing.root == root
        || !(existing.root.is_dir()
            && marker::read(&existing.root).map(|still| still.marker) == Some(found))
}

/// Reconhece o diretório entre os candidatos, na ordem da D04: o marcador, depois o git common
/// dir e, como recurso para diretório sem escrita, o caminho canônico de um checkout sem marcador.
pub fn identify_in(candidates: &[Known], seen: &Seen) -> Identified {
    if let Some(found) = seen.ids()
        && let Some(known) = candidates
            .iter()
            .find(|known| known.checkout.id == found.checkout)
        && recognizes(&known.checkout, &seen.root, found)
    {
        return Identified::Known(known.clone());
    }
    let workspace = seen.git_common_dir.as_deref().and_then(|common| {
        candidates
            .iter()
            .find(|known| known.checkout.git_common_dir.as_deref() == Some(Path::new(common)))
            .map(|known| known.checkout.workspace_id)
    });
    let by_path = candidates.iter().find(|known| {
        known.checkout.identity == Identity::PathFallback && known.checkout.root == seen.root
    });
    match by_path {
        Some(known) => Identified::Known(known.clone()),
        None => Identified::New { workspace },
    }
}

/// Reconhece cada diretório visto, numa leitura em lote.
fn identify(conn: &rusqlite::Connection, seen: &[&Seen]) -> Result<Vec<Identified>, DbError> {
    let candidates = candidates(conn, seen)?;
    Ok(seen
        .iter()
        .map(|seen| identify_in(&candidates, seen))
        .collect())
}

/// O diretório que a ação recebe e os ancestrais dele, vistos no disco antes da transação que
/// decide o que fazer.
pub struct Probe {
    pub target: Seen,
    exists: bool,
    /// Do pai do diretório até a raiz do sistema de arquivos.
    ancestors: Vec<Seen>,
}

impl Probe {
    pub fn of(dir: &Path) -> Result<Self, DbError> {
        let (target, exists) = target_path(dir)?;
        let ancestors = target
            .ancestors()
            .skip(1)
            .map(|ancestor| Seen::of(ancestor.to_path_buf()))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            target: Seen::of(target)?,
            exists,
            ancestors,
        })
    }
}

/// Se `target` é um repositório interno do workspace que tem a raiz em `ancestor`: a busca de
/// repositórios a partir dessa raiz o encontra.
fn found_from_root(ancestor: (&Seen, &Identified), target: &Seen) -> bool {
    let (seen, identified) = ancestor;
    target.git_common_dir.is_some()
        && matches!(identified, Identified::Known(known) if known.workspace_root)
        && search::finds(&seen.root, &target.root)
}

/// O que a ação vai fazer no diretório e qual diretório ela abre como checkout; a consulta e a
/// ação decidem pela mesma função.
pub fn decide<'p>(
    tx: &Transaction<'_>,
    probe: &'p Probe,
) -> Result<(WorkspaceAvailability, &'p Seen), DbError> {
    let candidates = probe_candidates(tx, &[probe])?;
    Ok(decide_among(&candidates, probe))
}

/// Os checkouts registrados que podem ser os diretórios das sondas ou um ancestral deles, numa
/// leitura em lote, para [`decide_among`] e [`identify_in`].
pub fn probe_candidates(
    conn: &rusqlite::Connection,
    probes: &[&Probe],
) -> Result<Vec<Known>, DbError> {
    let seen: Vec<&Seen> = probes
        .iter()
        .flat_map(|probe| std::iter::once(&probe.target).chain(&probe.ancestors))
        .collect();
    candidates(conn, &seen)
}

/// Como [`decide`], com os checkouts candidatos já lidos.
pub fn decide_among<'p>(
    candidates: &[Known],
    probe: &'p Probe,
) -> (WorkspaceAvailability, &'p Seen) {
    let identified: Vec<Identified> = std::iter::once(&probe.target)
        .chain(&probe.ancestors)
        .map(|seen| identify_in(candidates, seen))
        .collect();
    if probe.exists
        && let Some(workspace) = identified[0].owner()
    {
        return (WorkspaceAvailability::Open { workspace }, &probe.target);
    }
    // O repositório mais próximo que contém o diretório, quando ele mesmo não é um.
    let mut repository = None;
    for (ancestor, identified) in probe.ancestors.iter().zip(&identified[1..]) {
        if let Some(workspace) = identified.owner() {
            // Um repositório interno ainda não registrado entra no workspace como os outros.
            if probe.exists && found_from_root((ancestor, identified), &probe.target) {
                return (WorkspaceAvailability::Open { workspace }, &probe.target);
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
            return (availability, ancestor);
        }
        if repository.is_none()
            && probe.target.git_common_dir.is_none()
            && ancestor.git_common_dir.is_some()
        {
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
    (availability, &probe.target)
}

const fn vcs_of(common: Option<&str>) -> Vcs {
    if common.is_some() {
        Vcs::Git
    } else {
        Vcs::None
    }
}

/// Um checkout a registrar, reconhecido pelo marcador.
pub struct NewCheckout<'a> {
    pub id: CheckoutId,
    pub workspace: WorkspaceId,
    /// A raiz, em UTF-8.
    pub root: &'a str,
    /// O git common dir, se o diretório tem git.
    pub common: Option<&'a str>,
    /// Se o checkout é a raiz do workspace.
    pub workspace_root: bool,
}

/// Registra os checkouts, muitos por `INSERT`.
pub fn insert_checkouts(
    tx: &Transaction<'_>,
    checkouts: &[NewCheckout<'_>],
    now: Timestamp,
) -> Result<(), DbError> {
    let now = now.as_millis();
    let identity = Identity::Marker.as_str();
    let vcs: Vec<&str> = checkouts
        .iter()
        .map(|checkout| vcs_of(checkout.common).as_str())
        .collect();
    let rows: Vec<[&dyn ToSql; 9]> = checkouts
        .iter()
        .zip(&vcs)
        .map(|(checkout, vcs)| {
            [
                checkout.id.as_bytes() as &dyn ToSql,
                checkout.workspace.as_bytes(),
                &checkout.root,
                vcs,
                &checkout.common,
                &identity,
                &checkout.workspace_root,
                &now,
                &now,
            ]
        })
        .collect();
    batch::insert(
        tx,
        "checkouts",
        [
            "id",
            "workspace_id",
            "root_path",
            "vcs",
            "git_common_dir",
            "identity",
            "workspace_root",
            "created_at",
            "last_opened_at",
        ],
        "",
        &rows,
    )
}

/// Atualiza cada checkout reconhecido com o que o disco diz dele agora, num statement por bloco;
/// `opened_at` marca uma abertura.
fn update_checkouts(
    tx: &Transaction<'_>,
    seen: &[(CheckoutId, &Seen)],
    opened_at: Option<Timestamp>,
) -> Result<(), DbError> {
    let opened_at = opened_at.map(Timestamp::as_millis);
    let vcs: Vec<&str> = seen
        .iter()
        .map(|(_, seen)| vcs_of(seen.git_common_dir.as_deref()).as_str())
        .collect();
    let rows: Vec<[&dyn ToSql; 5]> = seen
        .iter()
        .zip(&vcs)
        .map(|((checkout, seen), vcs)| {
            [
                checkout.as_bytes() as &dyn ToSql,
                &seen.root_text,
                vcs,
                &seen.git_common_dir,
                &opened_at,
            ]
        })
        .collect();
    batch::rows(
        tx,
        "UPDATE checkouts SET root_path = seen.column2, vcs = seen.column3,
         git_common_dir = seen.column4, last_opened_at = coalesce(seen.column5, last_opened_at)
         FROM (VALUES {rows}) AS seen WHERE checkouts.id = seen.column1",
        &rows,
    )
}

/// Um checkout que ganha o marcador no diretório visto.
pub struct Marking<'a> {
    pub seen: &'a Seen,
    pub workspace: WorkspaceId,
    pub checkout: CheckoutId,
    pub kind: Kind,
}

/// Grava o marcador de cada checkout no diretório visto e registra, num statement por bloco, como
/// cada um é reconhecido.
///
/// Quando o diretório não aceita escrita, o checkout fica identificado pelo caminho canônico e
/// volta um aviso.
pub fn mark(tx: &Transaction<'_>, checkouts: &[Marking<'_>]) -> Result<Vec<OpenWarning>, DbError> {
    let mut warnings = Vec::new();
    let mut identities = Vec::with_capacity(checkouts.len());
    for marking in checkouts {
        let wanted = Found {
            marker: Marker {
                workspace: marking.workspace,
                checkout: marking.checkout,
            },
            kind: Some(marking.kind),
        };
        let seen = marking.seen;
        let identity = if seen.marker == Some(wanted) {
            Identity::Marker
        } else {
            match marker::write(&seen.root, wanted.marker, marking.kind) {
                Ok(()) => Identity::Marker,
                // Um marcador com os mesmos ids, como o do M1, continua reconhecendo o checkout
                // mesmo sem poder ser regravado no formato novo.
                Err(_) if seen.ids() == Some(wanted.marker) => Identity::Marker,
                Err(error) => {
                    warnings.push(OpenWarning::MarkerNotWritten {
                        dir: seen.root.clone(),
                        reason: error.to_string(),
                    });
                    Identity::PathFallback
                }
            }
        };
        identities.push(identity.as_str());
    }
    let rows: Vec<[&dyn ToSql; 2]> = checkouts
        .iter()
        .zip(&identities)
        .map(|(marking, identity)| [marking.checkout.as_bytes() as &dyn ToSql, identity])
        .collect();
    batch::rows(
        tx,
        "UPDATE checkouts SET identity = marked.column2
         FROM (VALUES {rows}) AS marked WHERE checkouts.id = marked.column1",
        &rows,
    )?;
    Ok(warnings)
}

const fn kind_of(workspace_root: bool) -> Kind {
    if workspace_root {
        Kind::Workspace
    } else {
        Kind::Checkout
    }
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
    let identified = identify_in(&candidates(tx, &[seen])?, seen);
    let (workspace, checkout, current, workspace_root) = match identified {
        Identified::Known(known) => {
            let checkout = known.checkout;
            update_checkouts(tx, &[(checkout.id, seen)], Some(now))?;
            let root = known.workspace_root;
            (
                checkout.workspace_id,
                checkout.id,
                checkout.repository_id,
                root,
            )
        }
        Identified::New { workspace: owner } => {
            // O checkout que cria o workspace é a raiz dele.
            let (workspace, workspace_root) = match owner.or(decided) {
                Some(workspace) => (workspace, false),
                None => (insert_workspace(tx, &seen.root, now)?, true),
            };
            let checkout = NewCheckout {
                id: CheckoutId::new(),
                workspace,
                root: &seen.root_text,
                common: seen.git_common_dir.as_deref(),
                workspace_root,
            };
            insert_checkouts(tx, std::slice::from_ref(&checkout), now)?;
            (workspace, checkout.id, None, workspace_root)
        }
    };
    tx.execute(
        "UPDATE workspaces SET last_opened_at = ?2 WHERE id = ?1",
        params![workspace.as_bytes(), now.as_millis()],
    )?;
    let linking = Linking {
        checkout,
        current,
        root: &seen.root,
        common: seen.git_common_dir.as_deref(),
    };
    repositories::link(tx, workspace, &[linking], now)?;
    let marking = Marking {
        seen,
        workspace,
        checkout,
        kind: kind_of(workspace_root),
    };
    let warnings = mark(tx, &[marking])?;
    Ok((workspace, checkout, warnings))
}

/// Registra no workspace as pastas que a busca encontrou dentro de `root` e devolve os avisos.
///
/// Cada pasta vira um checkout do workspace com o próprio marcador, reconhecido como na abertura,
/// e entra no repositório dela. Uma pasta que pertence a outro workspace, pelo marcador ou pelo
/// git common dir, é adotada como [`adoption::adopt`] diz: quando o repositório dela é a raiz do
/// workspace antigo, ele vem para este workspace com o workspace antigo inteiro; senão, a pasta
/// fica onde está.
///
/// Lê e grava em lote: a identificação, a adoção, o registro dos checkouts, o vínculo com os
/// repositórios e a identidade de cada um, e não uma rodada de consultas por pasta.
fn register(
    tx: &Transaction<'_>,
    now: Timestamp,
    workspace: WorkspaceId,
    root: &Path,
    found: &[Seen],
) -> Result<Vec<OpenWarning>, DbError> {
    let folders: Vec<(&Seen, &Path)> = found
        .iter()
        .filter_map(|seen| Some((seen, seen.root.strip_prefix(root).ok()?)))
        .collect();
    let seen: Vec<&Seen> = folders.iter().map(|(seen, _)| *seen).collect();
    let before = identify(tx, &seen)?;
    let strays: Vec<Stray<'_>> = folders
        .iter()
        .zip(&before)
        .filter_map(|((seen, path), identified)| {
            let from = identified.owner().filter(|&owner| owner != workspace)?;
            let known = match identified {
                Identified::Known(known) => Some(&known.checkout),
                Identified::New { .. } => None,
            };
            Some(Stray {
                from,
                checkout: known.map(|checkout| checkout.id),
                repository: known.and_then(|checkout| checkout.repository_id),
                common: seen.git_common_dir.as_deref(),
                path,
            })
        })
        .collect();
    let adopted = adoption::adopt(tx, now, workspace, &strays)?;
    // As pastas de outro workspace que não veio ficam onde estão.
    let (folders, before): (Vec<_>, Vec<_>) = folders
        .into_iter()
        .zip(before)
        .filter(|(_, identified)| {
            identified
                .owner()
                .is_none_or(|owner| owner == workspace || adopted.contains(&owner))
        })
        .unzip();
    // A adoção muda o workspace e o repositório dos checkouts que trouxe.
    let identified = if adopted.is_empty() {
        before
    } else {
        let seen: Vec<&Seen> = folders.iter().map(|(seen, _)| *seen).collect();
        identify(tx, &seen)?
    };
    let mut inserted = Vec::new();
    let mut updated = Vec::new();
    let mut registered = Vec::with_capacity(folders.len());
    for ((seen, _), identified) in folders.iter().zip(identified) {
        match identified {
            Identified::Known(known) => {
                updated.push((known.checkout.id, *seen));
                registered.push((
                    known.checkout.id,
                    known.checkout.repository_id,
                    known.workspace_root,
                ));
            }
            Identified::New { .. } => {
                let checkout = NewCheckout {
                    id: CheckoutId::new(),
                    workspace,
                    root: &seen.root_text,
                    common: seen.git_common_dir.as_deref(),
                    workspace_root: false,
                };
                registered.push((checkout.id, None, false));
                inserted.push(checkout);
            }
        }
    }
    insert_checkouts(tx, &inserted, now)?;
    update_checkouts(tx, &updated, None)?;
    let linking: Vec<Linking<'_>> = folders
        .iter()
        .zip(&registered)
        .map(|((seen, _), (checkout, current, _))| Linking {
            checkout: *checkout,
            current: *current,
            root: &seen.root,
            common: seen.git_common_dir.as_deref(),
        })
        .collect();
    let linked = repositories::link(tx, workspace, &linking, now)?;
    let paths: Vec<(RepositoryId, PathBuf)> = folders
        .iter()
        .zip(linked)
        .filter_map(|((_, path), repository)| Some((repository?, path.to_path_buf())))
        .collect();
    repositories::follow(tx, workspace, &paths)?;
    let marking: Vec<Marking<'_>> = folders
        .iter()
        .zip(&registered)
        .map(|((seen, _), (checkout, _, workspace_root))| Marking {
            seen,
            workspace,
            checkout: *checkout,
            kind: kind_of(*workspace_root),
        })
        .collect();
    mark(tx, &marking)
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
                checkout: self::checkout(tx, checkout)?,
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
    /// é a raiz de outro workspace é adotado com o workspace antigo inteiro, checkouts e threads, e
    /// o workspace antigo deixa de existir; um que não é a raiz do dele fica onde está (E39, E40).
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
        self.write(|tx, clock| {
            // Outra conexão pode ter movido a raiz enquanto o disco era lido: as pastas são da raiz
            // antiga, e o registro espera a busca que parte da nova.
            if repositories::workspace_root(tx, workspace)?.as_ref() != Some(&root) {
                return Ok(Vec::new());
            }
            register(tx, clock.now(), workspace, &root, &found)
        })
    }

    /// Os workspaces, do último aberto para o mais antigo.
    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, DbError> {
        list_workspaces(&self.conn)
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

    /// Um checkout pelo id.
    pub fn checkout(&self, id: CheckoutId) -> Result<Checkout, DbError> {
        checkout(&self.conn, id)
    }

    /// A raiz atual do workspace, o caminho registrado do checkout da raiz; `None` quando o
    /// workspace só tem checkouts fora dela.
    pub fn workspace_root(&self, workspace: WorkspaceId) -> Result<Option<PathBuf>, DbError> {
        repositories::workspace_root(&self.conn, workspace)
    }
}
