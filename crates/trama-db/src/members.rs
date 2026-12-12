//! O workspace virtual (#131, K31 a K38 do grill do M5b): um workspace sem pasta própria, com a
//! raiz numa pasta gerenciada e uma lista de membros, pastas em caminhos quaisquer, cada uma com
//! um apelido.
//!
//! Cada membro é um checkout do workspace com o apelido em `member_alias`. Um membro com git é
//! também um repositório do workspace, com o apelido no lugar do caminho relativo à raiz.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction, params};
use trama_core::{
    Availability, CheckoutId, RepositoryId, Thread, ThreadId, Timestamp, Vcs, WorkspaceId,
    WorkspaceKind,
};

use crate::adoption::{self, Stray};
use crate::marker::Kind;
use crate::repositories::workspace_root;
use crate::stored::parse;
use crate::workspaces::{
    self, Identified, Marking, NewCheckout, OpenWarning, Opened, Probe, Seen,
    WorkspaceAvailability, WorkspaceUnavailable,
};
use crate::{Db, DbError, batch};

/// Um membro de um workspace virtual.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// O apelido, o primeiro trecho dos caminhos que levam ao membro (`trama/src/x.rs`).
    pub alias: String,
    /// O checkout do membro.
    pub checkout: CheckoutId,
    /// A raiz real do membro, absoluta e canônica.
    pub root: PathBuf,
    /// Se o membro é um repositório git.
    pub vcs: Vcs,
    /// O repositório do membro, quando ele tem git.
    pub repository: Option<RepositoryId>,
    /// Se a pasta do membro ainda existe.
    pub availability: Availability,
}

impl trama_core::MemberFolder for Member {
    fn alias(&self) -> &str {
        &self.alias
    }

    fn folder(&self) -> &Path {
        &self.root
    }
}

/// O que a pessoa precisa saber da lista de membros gravada.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MemberWarning {
    /// O membro era a raiz de outro workspace, que veio inteiro, com as threads (E40).
    #[error(
        "o membro `{alias}` ({root}) era a raiz do workspace {workspace}, que entrou inteiro no \
         workspace virtual, com as threads dele"
    )]
    Adopted {
        alias: String,
        root: PathBuf,
        /// O nome do workspace adotado.
        workspace: String,
    },
    /// O membro não entrou.
    #[error("o membro `{alias}` ({root}) ficou de fora: {reason}")]
    Refused {
        alias: String,
        root: PathBuf,
        reason: MemberRefusal,
    },
    /// O caminho do membro não leva a uma pasta.
    #[error("o membro `{alias}` ficou de fora: {path} não é uma pasta")]
    Missing { alias: String, path: PathBuf },
    /// O marcador do membro não pôde ser gravado; ele fica reconhecido pelo caminho.
    #[error("o marcador do membro não foi gravado em {}: {reason}", dir.display())]
    Marker { dir: PathBuf, reason: String },
}

/// Por que uma pasta não entra como membro.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MemberRefusal {
    /// A pasta pertence a outro workspace sem ser a raiz dele (E39): é um repositório interno, um
    /// worktree ou uma pasta dentro dele.
    #[error(
        "a pasta pertence ao workspace {workspace}, com a raiz em {root}, sem ser a raiz dele; um \
         repositório pertence a um workspace só"
    )]
    InsideWorkspace { workspace: String, root: PathBuf },
    /// A pasta fica dentro de um repositório git que não é ela.
    #[error("a pasta fica dentro do repositório git em {repository_root}; use a raiz dele")]
    InsideRepository { repository_root: PathBuf },
    /// A pasta é outro membro ou fica dentro dele, ou contém outro membro.
    #[error("a pasta se sobrepõe ao membro `{alias}`")]
    InsideMember { alias: String },
    /// A pasta é a pasta gerenciada do workspace virtual ou fica dentro dela.
    #[error("a pasta é a pasta gerenciada do workspace virtual")]
    ManagedRoot,
}

/// Os membros do workspace, pelo apelido.
pub fn members_of(conn: &Connection, workspace: WorkspaceId) -> Result<Vec<Member>, DbError> {
    let mut statement = conn.prepare(
        "SELECT member_alias, id, root_path, vcs, repository_id FROM checkouts
         WHERE workspace_id = ?1 AND member_alias IS NOT NULL ORDER BY member_alias",
    )?;
    let rows = statement.query_map([workspace.as_bytes()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<Vec<u8>>>(4)?,
        ))
    })?;
    rows.map(|row| {
        let (alias, id, root, vcs, repository) = row?;
        let root = PathBuf::from(root);
        let availability = if root.is_dir() {
            Availability::Available
        } else {
            Availability::Unavailable
        };
        Ok(Member {
            alias,
            checkout: CheckoutId::from_bytes(&id)?,
            root,
            vcs: parse("checkouts.vcs", &vcs)?,
            repository: repository
                .map(|bytes| RepositoryId::from_bytes(&bytes))
                .transpose()?,
            availability,
        })
    })
    .collect()
}

/// O tipo do workspace; um workspace que não existe mais conta como diretório.
/// Os membros do workspace, quando ele é virtual; `None` num workspace que é um diretório.
pub fn virtual_members(
    conn: &Connection,
    workspace: WorkspaceId,
) -> Result<Option<Vec<Member>>, DbError> {
    if kind_of(conn, workspace)? == WorkspaceKind::Virtual {
        members_of(conn, workspace).map(Some)
    } else {
        Ok(None)
    }
}

pub fn kind_of(conn: &Connection, workspace: WorkspaceId) -> Result<WorkspaceKind, DbError> {
    let kind: Option<String> = conn
        .query_row(
            "SELECT kind FROM workspaces WHERE id = ?1",
            [workspace.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    kind.map_or(Ok(WorkspaceKind::Directory), |kind| {
        parse("workspaces.kind", &kind)
    })
}

/// Um membro pedido que passou pela conferência do disco.
struct Wanted<'a> {
    alias: &'a str,
    probe: Probe,
}

/// Um membro escolhido: o checkout dele e o que o disco diz dele.
struct Chosen<'a> {
    alias: &'a str,
    checkout: CheckoutId,
    seen: &'a Seen,
    repository: Option<RepositoryId>,
    /// Se o checkout ainda não existe e entra no lote dos novos.
    new: bool,
}

/// Recusa o membro cuja pasta se sobrepõe a outro: a de dentro, ou a segunda de duas iguais.
fn overlapping<'a>(wanted: &[Wanted<'a>], index: usize) -> Option<&'a str> {
    let root = &wanted[index].probe.target.root;
    wanted.iter().enumerate().find_map(|(other, candidate)| {
        let theirs = &candidate.probe.target.root;
        let inside = root != theirs && root.starts_with(theirs);
        let repeated = root == theirs && other < index;
        (other != index && (inside || repeated)).then_some(candidate.alias)
    })
}

impl Db {
    /// Cria um workspace virtual com o nome dado e a raiz gerenciada em `managed/<id>`, sem
    /// membros, e o abre no checkout da raiz.
    pub fn create_virtual_workspace(
        &mut self,
        name: &str,
        managed: &Path,
    ) -> Result<Opened, DbError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(DbError::EmptyName);
        }
        let workspace = WorkspaceId::new();
        let root = managed.join(workspace.to_string());
        fs::create_dir_all(&root).map_err(|error| DbError::InvalidDirectory {
            path: root.clone(),
            reason: error.to_string(),
        })?;
        let root = fs::canonicalize(&root).map_err(|error| DbError::InvalidDirectory {
            path: root.clone(),
            reason: error.to_string(),
        })?;
        let seen = Seen::of(root)?;
        let (checkout, warnings) = self.write(|tx, clock| {
            let now = clock.now();
            tx.execute(
                "INSERT INTO workspaces (id, name, created_at, last_opened_at, kind)
                 VALUES (?1, ?2, ?3, ?3, 'virtual')",
                params![workspace.as_bytes(), name, now.as_millis()],
            )?;
            let checkout = NewCheckout {
                id: CheckoutId::new(),
                workspace,
                root: &seen.root_text,
                common: None,
                workspace_root: true,
            };
            workspaces::insert_checkouts(tx, std::slice::from_ref(&checkout), now)?;
            let marking = Marking {
                seen: &seen,
                workspace,
                checkout: checkout.id,
                kind: Kind::Workspace,
            };
            Ok((checkout.id, workspaces::mark(tx, &[marking])?))
        })?;
        self.read(|tx| {
            Ok(Opened {
                workspace: workspaces::load_workspace(tx, workspace)?,
                checkout: workspaces::checkout(tx, checkout)?,
                repositories: crate::repositories::listed(tx, workspace)?,
                warnings,
            })
        })
    }

    /// Os membros do workspace, pelo apelido; nenhum num workspace que é um diretório.
    pub fn members(&self, workspace: WorkspaceId) -> Result<Vec<Member>, DbError> {
        members_of(&self.conn, workspace)
    }

    /// Grava a lista de membros do workspace virtual, apelido e caminho, como a setting
    /// `workspace.members` diz, e devolve o que a pessoa precisa saber.
    ///
    /// Uma pasta sem git entra como checkout; uma com git, também como repositório, com o apelido
    /// no lugar do caminho. A raiz de outro workspace entra com o workspace inteiro, as threads
    /// inclusive (E40). Uma pasta que pertence a outro workspace sem ser a raiz dele, que fica
    /// dentro de um repositório git, que se sobrepõe a outro membro ou que não existe fica de fora
    /// (E39). Um membro que saiu da lista continua checkout do workspace, sem apelido.
    pub fn set_members(
        &mut self,
        workspace: WorkspaceId,
        members: &[(String, PathBuf)],
    ) -> Result<Vec<MemberWarning>, DbError> {
        let mut warnings = Vec::new();
        let mut wanted = Vec::new();
        for (alias, path) in members {
            match fs::canonicalize(path) {
                Ok(root) if root.is_dir() => wanted.push(Wanted {
                    alias,
                    probe: Probe::of(&root)?,
                }),
                _ => warnings.push(MemberWarning::Missing {
                    alias: alias.clone(),
                    path: path.clone(),
                }),
            }
        }
        let mut accepted = Vec::new();
        let mut refused = Vec::new();
        for index in 0..wanted.len() {
            match overlapping(&wanted, index) {
                Some(other) => refused.push(MemberWarning::Refused {
                    alias: wanted[index].alias.to_owned(),
                    root: wanted[index].probe.target.root.clone(),
                    reason: MemberRefusal::InsideMember {
                        alias: other.to_owned(),
                    },
                }),
                None => accepted.push(&wanted[index]),
            }
        }
        let written = self.write(|tx, clock| record(tx, clock.now(), workspace, &accepted))?;
        refused.extend(written);
        refused.extend(warnings);
        Ok(refused)
    }

    /// Cria uma thread no checkout, como [`Db::create_thread`], com o membro principal dado:
    /// numa thread na raiz de um workspace virtual, a pasta inicial do terminal e do agente ACP.
    pub fn create_thread_with_primary(
        &mut self,
        checkout: CheckoutId,
        primary: Option<CheckoutId>,
    ) -> Result<Thread, DbError> {
        self.create_thread_in(ThreadId::new(), checkout, primary, None, (None, false))
    }
}

/// Grava os membros aceitos na transação e devolve os avisos.
fn record(
    tx: &Transaction<'_>,
    now: Timestamp,
    workspace: WorkspaceId,
    wanted: &[&Wanted<'_>],
) -> Result<Vec<MemberWarning>, DbError> {
    if kind_of(tx, workspace)? != WorkspaceKind::Virtual {
        return Err(DbError::NotVirtual {
            workspace: workspace.to_string(),
        });
    }
    let place = Place {
        workspace,
        managed: workspace_root(tx, workspace)?,
        current: members_of(tx, workspace)?,
    };
    let mut warnings = Vec::new();
    let mut chosen: Vec<Chosen<'_>> = Vec::new();
    // Os checkouts que as pastas pedidas e os ancestrais delas podem ser saem numa leitura só: as
    // pastas que se sobrepõem já ficaram de fora, então um membro não muda a decisão de outro.
    let probes: Vec<&Probe> = wanted.iter().map(|want| &want.probe).collect();
    let candidates = workspaces::probe_candidates(tx, &probes)?;
    for want in wanted {
        let (member, warning) = choose(tx, now, (&place, &candidates), want)?;
        chosen.extend(member);
        warnings.extend(warning);
    }
    let new: Vec<NewCheckout<'_>> = chosen
        .iter()
        .filter(|chosen| chosen.new)
        .map(|chosen| NewCheckout {
            id: chosen.checkout,
            workspace,
            root: &chosen.seen.root_text,
            common: chosen.seen.git_common_dir.as_deref(),
            workspace_root: false,
        })
        .collect();
    workspaces::insert_checkouts(tx, &new, now)?;
    tx.execute(
        "UPDATE checkouts SET member_alias = NULL WHERE workspace_id = ?1",
        [workspace.as_bytes()],
    )?;
    let rows: Vec<[&dyn ToSql; 2]> = chosen
        .iter()
        .map(|chosen| [chosen.checkout.as_bytes() as &dyn ToSql, &chosen.alias])
        .collect();
    batch::rows(
        tx,
        "UPDATE checkouts SET member_alias = named.column2
         FROM (VALUES {rows}) AS named WHERE checkouts.id = named.column1",
        &rows,
    )?;
    link(tx, now, workspace, &chosen)?;
    let marking: Vec<Marking<'_>> = chosen
        .iter()
        .map(|chosen| Marking {
            seen: chosen.seen,
            workspace,
            checkout: chosen.checkout,
            kind: Kind::Checkout,
        })
        .collect();
    let marked = workspaces::mark(tx, &marking)?;
    warnings.extend(marked.into_iter().map(|warning| match warning {
        OpenWarning::MarkerNotWritten { dir, reason } => MemberWarning::Marker { dir, reason },
    }));
    Ok(warnings)
}

/// O workspace virtual que recebe os membros.
struct Place {
    workspace: WorkspaceId,
    /// A pasta gerenciada.
    managed: Option<PathBuf>,
    /// Os membros de antes.
    current: Vec<Member>,
}

/// Decide se a pasta pedida entra como membro: o membro escolhido e o aviso, quando há um.
fn choose<'a>(
    tx: &Transaction<'_>,
    now: Timestamp,
    (place, candidates): (&Place, &[workspaces::Known]),
    want: &'a Wanted<'a>,
) -> Result<(Option<Chosen<'a>>, Option<MemberWarning>), DbError> {
    let refuse = |reason| {
        Ok((
            None,
            Some(MemberWarning::Refused {
                alias: want.alias.to_owned(),
                root: want.probe.target.root.clone(),
                reason,
            }),
        ))
    };
    let target = &want.probe.target;
    match workspaces::decide_among(candidates, &want.probe).0 {
        WorkspaceAvailability::Open { workspace: owner } => {
            let identified = workspaces::identify_in(candidates, &want.probe.target);
            open(tx, now, place, (owner, identified), want)
        }
        WorkspaceAvailability::OpenEnclosing {
            workspace: owner,
            checkout_root,
        } => refuse(enclosing(tx, place, owner, &checkout_root)?),
        WorkspaceAvailability::Create => Ok((Some(fresh(want.alias, target)), None)),
        WorkspaceAvailability::Unavailable(WorkspaceUnavailable::InsideRepository {
            repository_root,
            ..
        }) => refuse(MemberRefusal::InsideRepository { repository_root }),
        WorkspaceAvailability::Unavailable(WorkspaceUnavailable::InsideWorkspace {
            workspace: owner,
            ..
        }) => refuse(other_workspace(tx, owner)?),
    }
}

/// Uma pasta que já pertence a um workspace: um checkout deste, que vira membro, a raiz de
/// outro, que vem inteira, ou uma pasta de outro, recusada.
fn open<'a>(
    tx: &Transaction<'_>,
    now: Timestamp,
    place: &Place,
    (owner, identified): (WorkspaceId, Identified),
    want: &'a Wanted<'a>,
) -> Result<(Option<Chosen<'a>>, Option<MemberWarning>), DbError> {
    let target = &want.probe.target;
    let workspace = place.workspace;
    let reason = match (owner == workspace, identified) {
        (true, Identified::Known(known)) if known.workspace_root => MemberRefusal::ManagedRoot,
        (true, Identified::Known(known)) => {
            let chosen = Chosen {
                alias: want.alias,
                checkout: known.checkout.id,
                seen: target,
                repository: known.checkout.repository_id,
                new: false,
            };
            return Ok((Some(chosen), None));
        }
        (true, Identified::New { .. }) => {
            return Ok((Some(fresh(want.alias, target)), None));
        }
        (false, Identified::Known(known)) if known.workspace_root => {
            return adopt(tx, now, workspace, owner, &known, want);
        }
        (false, _) => other_workspace(tx, owner)?,
    };
    let refused = MemberWarning::Refused {
        alias: want.alias.to_owned(),
        root: target.root.clone(),
        reason,
    };
    Ok((None, Some(refused)))
}

/// Por que uma pasta dentro de um checkout não entra: o checkout é de outro workspace, a pasta
/// gerenciada ou outro membro.
fn enclosing(
    tx: &Transaction<'_>,
    place: &Place,
    owner: WorkspaceId,
    checkout_root: &Path,
) -> Result<MemberRefusal, DbError> {
    if owner != place.workspace {
        return other_workspace(tx, owner);
    }
    if place.managed.as_deref() == Some(checkout_root) {
        return Ok(MemberRefusal::ManagedRoot);
    }
    let alias = place
        .current
        .iter()
        .find(|member| member.root == checkout_root)
        .map_or_else(|| checkout_root.display().to_string(), |m| m.alias.clone());
    Ok(MemberRefusal::InsideMember { alias })
}

/// Traz a raiz de outro workspace como membro, com o workspace inteiro (E40).
fn adopt<'a>(
    tx: &Transaction<'_>,
    now: Timestamp,
    workspace: WorkspaceId,
    owner: WorkspaceId,
    known: &workspaces::Known,
    want: &'a Wanted<'a>,
) -> Result<(Option<Chosen<'a>>, Option<MemberWarning>), DbError> {
    let target = &want.probe.target;
    let name = workspaces::load_workspace(tx, owner)?.name;
    let stray = Stray {
        from: owner,
        checkout: Some(known.checkout.id),
        repository: known.checkout.repository_id,
        common: target.git_common_dir.as_deref(),
        path: Path::new(want.alias),
    };
    if adoption::adopt(tx, now, workspace, &[stray])?.is_empty() {
        let refused = MemberWarning::Refused {
            alias: want.alias.to_owned(),
            root: target.root.clone(),
            reason: other_workspace(tx, owner)?,
        };
        return Ok((None, Some(refused)));
    }
    let repository = workspaces::checkout(tx, known.checkout.id)?.repository_id;
    Ok((
        Some(Chosen {
            alias: want.alias,
            checkout: known.checkout.id,
            seen: target,
            repository,
            new: false,
        }),
        Some(MemberWarning::Adopted {
            alias: want.alias.to_owned(),
            root: target.root.clone(),
            workspace: name,
        }),
    ))
}

/// A recusa de uma pasta que pertence a outro workspace (E39).
fn other_workspace(tx: &Transaction<'_>, owner: WorkspaceId) -> Result<MemberRefusal, DbError> {
    let name = workspaces::load_workspace(tx, owner)?.name;
    let root = workspace_root(tx, owner)?.unwrap_or_default();
    Ok(MemberRefusal::InsideWorkspace {
        workspace: name,
        root,
    })
}

/// A pasta como checkout novo do workspace, gravado depois, com os outros novos, num lote só.
fn fresh<'a>(alias: &'a str, seen: &'a Seen) -> Chosen<'a> {
    Chosen {
        alias,
        checkout: CheckoutId::new(),
        seen,
        repository: None,
        new: true,
    }
}

/// Liga cada membro com git ao repositório dele, com o apelido no lugar do caminho: o que ele já
/// tem, o do workspace com o mesmo git common dir ou um novo.
fn link(
    tx: &Transaction<'_>,
    now: Timestamp,
    workspace: WorkspaceId,
    chosen: &[Chosen<'_>],
) -> Result<(), DbError> {
    let known: Vec<(RepositoryId, String)> = {
        let mut statement =
            tx.prepare("SELECT id, git_common_dir FROM repositories WHERE workspace_id = ?1")?;
        let rows = statement.query_map([workspace.as_bytes()], |row| {
            Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (id, common) = row?;
            Ok((RepositoryId::from_bytes(&id)?, common))
        })
        .collect::<Result<_, DbError>>()?
    };
    // Um apelido pode passar de um repositório a outro: os caminhos saem do caminho antes de
    // voltar com o apelido novo.
    tx.execute(
        "UPDATE repositories SET path = '#' || hex(id) WHERE workspace_id = ?1",
        [workspace.as_bytes()],
    )?;
    let linked = linking(&known, chosen);
    let stamp = now.as_millis();
    let common_rows: Vec<[&dyn ToSql; 2]> = linked
        .existing
        .iter()
        .map(|(id, common)| [id.as_bytes() as &dyn ToSql, common])
        .collect();
    batch::rows(
        tx,
        "UPDATE repositories SET git_common_dir = found.column2
         FROM (VALUES {rows}) AS found WHERE repositories.id = found.column1",
        &common_rows,
    )?;
    let new_rows: Vec<[&dyn ToSql; 5]> = linked
        .created
        .iter()
        .map(|(id, common, alias)| {
            [
                id.as_bytes() as &dyn ToSql,
                workspace.as_bytes() as &dyn ToSql,
                alias,
                common,
                &stamp,
            ]
        })
        .collect();
    batch::insert(
        tx,
        "repositories",
        ["id", "workspace_id", "path", "git_common_dir", "created_at"],
        "",
        &new_rows,
    )?;
    let checkout_rows: Vec<[&dyn ToSql; 2]> = linked
        .checkouts
        .iter()
        .map(|(checkout, repository)| {
            [
                checkout.as_bytes() as &dyn ToSql,
                repository.as_bytes() as &dyn ToSql,
            ]
        })
        .collect();
    batch::rows(
        tx,
        "UPDATE checkouts SET repository_id = linked.column2
         FROM (VALUES {rows}) AS linked WHERE checkouts.id = linked.column1",
        &checkout_rows,
    )?;
    let path_rows: Vec<[&dyn ToSql; 2]> = linked
        .paths
        .iter()
        .map(|(repository, alias)| [repository.as_bytes() as &dyn ToSql, alias])
        .collect();
    batch::rows(
        tx,
        "UPDATE repositories SET path = named.column2
         FROM (VALUES {rows}) AS named WHERE repositories.id = named.column1",
        &path_rows,
    )
}

/// O que [`link`] grava, decidido antes, para ir ao banco em lote.
#[derive(Default)]
struct Linked<'a> {
    /// Os repositórios que já existem, com o git common dir de agora.
    existing: Vec<(RepositoryId, &'a str)>,
    /// Os repositórios novos: o id, o git common dir e o apelido, o caminho dele.
    created: Vec<(RepositoryId, &'a str, &'a str)>,
    /// O repositório de cada checkout de membro com git.
    checkouts: Vec<(CheckoutId, RepositoryId)>,
    /// O caminho de cada repositório que já existia: o apelido do primeiro membro dele.
    paths: Vec<(RepositoryId, &'a str)>,
}

/// O repositório de cada membro com git: o que ele já tem, o do workspace com o mesmo git common
/// dir ou um novo; o primeiro membro de cada repositório dá o apelido ao caminho dele.
fn linking<'a>(known: &[(RepositoryId, String)], chosen: &'a [Chosen<'a>]) -> Linked<'a> {
    let mut linked = Linked::default();
    let mut named: Vec<RepositoryId> = Vec::new();
    for member in chosen {
        let Some(common) = member.seen.git_common_dir.as_deref() else {
            continue;
        };
        let found = member.repository.or_else(|| {
            known
                .iter()
                .find(|(_, known)| known == common)
                .map(|(id, _)| *id)
        });
        let created = linked
            .created
            .iter()
            .find(|(_, known, _)| *known == common)
            .map(|(id, _, _)| *id);
        let repository = match (found, created) {
            (Some(id), _) => {
                linked.existing.push((id, common));
                id
            }
            (None, Some(id)) => id,
            (None, None) => {
                let id = RepositoryId::new();
                linked.created.push((id, common, member.alias));
                named.push(id);
                id
            }
        };
        linked.checkouts.push((member.checkout, repository));
        if !named.contains(&repository) {
            named.push(repository);
            linked.paths.push((repository, member.alias));
        }
    }
    linked
}

/// O membro principal gravado na thread.
pub fn primary_of(conn: &Connection, thread: ThreadId) -> Result<Option<CheckoutId>, DbError> {
    let primary: Option<Option<Vec<u8>>> = conn
        .query_row(
            "SELECT primary_checkout_id FROM threads WHERE id = ?1",
            [thread.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    primary
        .flatten()
        .map(|bytes| CheckoutId::from_bytes(&bytes))
        .transpose()
        .map_err(Into::into)
}
