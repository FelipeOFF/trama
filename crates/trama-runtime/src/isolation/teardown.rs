//! O recolhimento da cópia (K13 e K19): arquivar, apagar, listar e limpar os checkouts isolados,
//! e o sync das peças pela linha do tempo em volta do turno de provider.
//!
//! Recolher sincroniza a cópia, dispara o `WorktreeRemove`, tira os worktrees e as montagens e
//! apaga a pasta; a thread volta ao checkout de origem. O trabalho não mesclado fica na branch ou
//! na linha do tempo, salvo com `--discard`. Um worktree com mudanças não commitadas ganha antes
//! um commit na branch dele, para nada se perder com a pasta.

use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Map;
use std::collections::HashMap;
use tokio::sync::mpsc;

use trama_core::{HookEvent, Thread, ThreadId, Timestamp, WorkspaceId};
use trama_db::{IsolatedPiece, Isolation, IsolationKind, SyncWarning, UnmergedTimelines};
use trama_hooks::Firing;
use trama_llm::CancellationToken;

use super::{IsolationSettings, PieceLabel, git};
use crate::runtime::Inner;
use crate::{Runtime, RuntimeError, TurnEvent};

/// A mensagem do commit que guarda as mudanças não commitadas de um worktree que sai.
const SNAPSHOT: &str = "trama: guarda as mudanças não commitadas do checkout isolado";

/// O trabalho de uma cópia que ainda não chegou à pasta original, peça por peça.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unmerged {
    /// As peças com trabalho fora da origem.
    pub pieces: Vec<PieceLeft>,
}

/// Uma peça com trabalho que a origem não tem.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PieceLeft {
    /// Onde a peça fica na cópia.
    pub place: PieceLabel,
    pub left: Left,
}

/// O que uma peça tem que a origem não tem.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Left {
    /// Quantos arquivos do worktree têm mudança não commitada.
    pub uncommitted: usize,
    /// Os commits da branch que a branch atual da origem não tem.
    pub ahead: Option<Ahead>,
    /// Se a linha do tempo de uma peça sem git tem edições que a origem não tem.
    pub timeline: bool,
}

impl Left {
    const fn is_empty(&self) -> bool {
        self.uncommitted == 0 && self.ahead.is_none() && !self.timeline
    }
}

/// Os commits de uma branch que outra não tem.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ahead {
    pub commits: usize,
    pub branch: String,
    /// A branch atual da origem, ou `HEAD` num HEAD destacado.
    pub into: String,
}

impl Unmerged {
    pub const fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Se a peça com o rótulo tem trabalho não mesclado.
    fn has(&self, label: &str) -> bool {
        self.pieces.iter().any(|piece| piece.place.label() == label)
    }

    /// Uma linha por pendência, para a pessoa, em PT-BR.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for piece in &self.pieces {
            let place = &piece.place;
            if piece.left.uncommitted > 0 {
                lines.push(format!(
                    "{place}: {} arquivo(s) com mudança não commitada no worktree",
                    piece.left.uncommitted
                ));
            }
            if let Some(ahead) = &piece.left.ahead {
                lines.push(format!(
                    "{place}: {} commit(s) na branch {} que {} não tem",
                    ahead.commits, ahead.branch, ahead.into
                ));
            }
            if piece.left.timeline {
                lines.push(format!(
                    "{place}: edições da cópia que a pasta original ainda não tem"
                ));
            }
        }
        lines
    }
}

/// The fingerprint of the unmerged work a list of losses showed.
///
/// It covers the lines, branch tips, index, uncommitted file contents and timeline heads. Deleting with it discards only that work (#161).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnmergedSeal(u64);

/// What a delete discards: nothing, everything, or only the work a list showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Discard {
    Nothing,
    All,
    Seen(UnmergedSeal),
}

/// Um checkout isolado do `trama checkout list`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckoutListing {
    pub thread: ThreadId,
    pub title: Option<String>,
    /// Se a thread está arquivada.
    pub archived: bool,
    /// A pasta da cópia.
    pub root: PathBuf,
    /// As branches dos worktrees, pelo rótulo da peça.
    pub branches: Vec<(String, String)>,
    /// O tamanho da pasta no disco, com os ignorados, como o `target/`.
    pub size: u64,
    /// O último turno da thread: quando ela recebeu o último prompt.
    pub last_turn: Option<Timestamp>,
    /// O que falta mesclar.
    pub unmerged: Unmerged,
}

/// O que o `trama checkout prune` fez com um checkout isolado fora de uso.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Pruned {
    pub thread: ThreadId,
    pub root: PathBuf,
    /// Por que o checkout está fora de uso, em PT-BR.
    pub reason: String,
    /// Se a pasta saiu; um checkout com trabalho não mesclado fica sem `--discard`.
    pub removed: bool,
    /// O trabalho não mesclado, que ficou ou que o `--discard` descartou.
    pub unmerged: Unmerged,
}

/// Traz para as linhas do tempo o disco das peças da cópia que não têm git, antes e depois do
/// turno de provider: o merge, o arquivamento e a conferência do que falta mesclar partem delas.
pub async fn sync_copies(inner: &Inner, thread: ThreadId) -> Vec<SyncWarning> {
    let synced = inner
        .db
        .run(move |db| {
            let isolation = db.working_isolation(thread)?;
            Ok(sync_in(db, isolation.as_slice()))
        })
        .await;
    synced.unwrap_or_else(|error| {
        tracing::warn!(%error, "the isolated checkout did not sync");
        Vec::new()
    })
}

/// Como [`sync_copies`], com as cópias já lidas do banco.
async fn sync_isolations(inner: &Inner, isolations: &[Isolation]) -> Vec<SyncWarning> {
    let isolations = isolations.to_vec();
    let synced = inner.db.run(move |db| Ok(sync_in(db, &isolations))).await;
    synced.unwrap_or_else(|error| {
        tracing::warn!(%error, "the isolated checkout did not sync");
        Vec::new()
    })
}

/// O sync de cada peça viva sem git das cópias: cada uma é um checkout montado, que o sync traz
/// para a linha do tempo dele.
fn sync_in(db: &mut trama_db::Db, isolations: &[Isolation]) -> Vec<SyncWarning> {
    let mut warnings = Vec::new();
    let pieces = isolations.iter().flat_map(|isolation| &isolation.pieces);
    for piece in pieces.filter(|piece| piece.kind == IsolationKind::Timeline) {
        let Some(checkout) = piece.checkout else {
            continue;
        };
        match db.sync_only(checkout) {
            Ok(synced) => warnings.extend(synced.warnings),
            Err(error) => warnings.push(SyncWarning::RepositorySkipped {
                checkout,
                reason: error.to_string(),
            }),
        }
    }
    warnings
}

/// O trabalho da cópia que ainda não chegou à origem, peça por peça, depois de um sync das peças
/// sem git.
async fn unmerged(inner: &Inner, isolation: &Isolation) -> Result<Unmerged, RuntimeError> {
    let mut found = unmerged_all(inner, std::slice::from_ref(isolation)).await?;
    Ok(found.pop().unwrap_or_default())
}

/// O trabalho de cada cópia que ainda não chegou à origem, na ordem dada. As pastas de origem e as
/// linhas do tempo de todas vêm do banco numa leitura só; o git roda fora do banco.
async fn unmerged_all(
    inner: &Inner,
    isolations: &[Isolation],
) -> Result<Vec<Unmerged>, RuntimeError> {
    sync_isolations(inner, isolations).await;
    let threads: Vec<ThreadId> = isolations
        .iter()
        .map(|isolation| isolation.thread)
        .collect();
    let origins: Vec<_> = isolations
        .iter()
        .flat_map(|isolation| isolation.pieces.iter().map(|piece| piece.origin))
        .collect();
    let (roots, timelines) = inner
        .db
        .run(move |db| {
            Ok((
                db.checkout_roots(&origins)?,
                db.timelines_unmerged(&threads)?,
            ))
        })
        .await?;
    let env = git::environment(inner.home.as_deref());
    let isolations = isolations.to_vec();
    tokio::task::spawn_blocking(move || {
        let mut roots = roots.iter();
        isolations
            .iter()
            .map(|isolation| {
                let pending = timelines.get(&isolation.thread);
                let pieces = isolation
                    .pieces
                    .iter()
                    .zip(roots.by_ref())
                    .filter_map(|(piece, origin)| {
                        let left = match piece.kind {
                            IsolationKind::Git => git_left(&env, piece, origin),
                            IsolationKind::Timeline => Left {
                                timeline: pending.is_some_and(|set| set.contains(&piece.label)),
                                ..Left::default()
                            },
                        };
                        (!left.is_empty()).then(|| PieceLeft {
                            place: PieceLabel::of(&piece.label),
                            left,
                        })
                    })
                    .collect();
                Unmerged { pieces }
            })
            .collect()
    })
    .await
    .map_err(|_| RuntimeError::Stopped)
}

struct Losses {
    lost: Vec<String>,
    seal: UnmergedSeal,
    heads: HashMap<trama_core::TimelineId, Vec<u8>>,
    roots: Vec<PathBuf>,
}

impl Losses {
    fn confirm(self, thread: ThreadId, discard: Discard) -> Result<Self, RuntimeError> {
        if (self.lost.is_empty() && discard == Discard::Nothing)
            || discard == Discard::Seen(self.seal)
        {
            return Ok(self);
        }
        Err(self.refusal(thread))
    }

    fn refusal(self, thread: ThreadId) -> RuntimeError {
        RuntimeError::UnmergedWork {
            thread,
            lost: self.lost,
            seal: self.seal,
        }
    }
}

async fn inspect_losses(inner: &Inner, copies: &[Isolation]) -> Result<Losses, RuntimeError> {
    let inputs = inspect_copies(inner, copies).await?;
    let env = git::environment(inner.home.as_deref());
    let copies = copies.to_vec();
    tokio::task::spawn_blocking(move || {
        let (lost, seal) = loss_lines(&env, &copies, &inputs)?;
        Ok(Losses {
            lost,
            seal,
            heads: inputs.timelines.heads,
            roots: inputs.roots,
        })
    })
    .await
    .map_err(|_| RuntimeError::Stopped)?
}

struct DeleteInspection {
    roots: Vec<PathBuf>,
    heads: Option<HashMap<trama_core::TimelineId, Vec<u8>>>,
}

async fn inspect_delete(
    inner: &Inner,
    thread: ThreadId,
    copies: &[Isolation],
    discard: Discard,
) -> Result<DeleteInspection, RuntimeError> {
    if discard != Discard::All {
        let checked = inspect_losses(inner, copies)
            .await?
            .confirm(thread, discard)?;
        return Ok(DeleteInspection {
            roots: checked.roots,
            heads: Some(checked.heads),
        });
    }
    let origins: Vec<_> = copies
        .iter()
        .flat_map(|copy| copy.pieces.iter().map(|piece| piece.origin))
        .collect();
    let roots = inner.db.run(move |db| db.checkout_roots(&origins)).await?;
    Ok(DeleteInspection { roots, heads: None })
}

struct CopyInputs {
    roots: Vec<PathBuf>,
    timelines: UnmergedTimelines,
}

async fn inspect_copies(inner: &Inner, copies: &[Isolation]) -> Result<CopyInputs, RuntimeError> {
    sync_isolations(inner, copies).await;
    let threads: Vec<_> = copies.iter().map(|copy| copy.thread).collect();
    let pieces = || copies.iter().flat_map(|copy| &copy.pieces);
    let origins: Vec<_> = pieces().map(|piece| piece.origin).collect();
    inner
        .db
        .run(move |db| {
            Ok(CopyInputs {
                roots: db.checkout_roots(&origins)?,
                timelines: db.inspect_unmerged_timelines(&threads)?,
            })
        })
        .await
}

fn loss_lines(
    env: &[(OsString, OsString)],
    copies: &[Isolation],
    inputs: &CopyInputs,
) -> Result<(Vec<String>, UnmergedSeal), RuntimeError> {
    let mut seal = std::collections::hash_map::DefaultHasher::new();
    let mut roots = inputs.roots.iter();
    let mut lost = Vec::new();
    for copy in copies {
        let mut unmerged = Unmerged::default();
        for (piece, origin) in copy.pieces.iter().zip(roots.by_ref()) {
            let left = match piece.kind {
                IsolationKind::Git => {
                    git_losses(env, piece, origin, &mut seal).map_err(|reason| {
                        RuntimeError::IsolationRefused {
                            thread: copy.thread,
                            reason,
                        }
                    })?
                }
                IsolationKind::Timeline => {
                    let pending = inputs.timelines.pending.get(&copy.thread);
                    let timeline = pending.is_some_and(|set| set.contains(&piece.label));
                    if timeline {
                        piece
                            .timeline
                            .and_then(|id| inputs.timelines.heads.get(&id))
                            .hash(&mut seal);
                    }
                    Left {
                        timeline,
                        ..Left::default()
                    }
                }
            };
            if !left.is_empty() {
                (copy.thread, &piece.label).hash(&mut seal);
                unmerged.pieces.push(PieceLeft {
                    place: PieceLabel::of(&piece.label),
                    left,
                });
            }
        }
        lost.extend(
            unmerged
                .lines()
                .into_iter()
                .map(|line| format!("{}: {line}", copy.root.display())),
        );
    }
    lost.hash(&mut seal);
    Ok((lost, UnmergedSeal(seal.finish())))
}

fn git_losses(
    env: &[(OsString, OsString)],
    piece: &IsolatedPiece,
    origin: &Path,
    seal: &mut impl Hasher,
) -> Result<Left, String> {
    let uncommitted = if piece.checkout.is_some() && piece.root.is_dir() {
        git::seal_uncommitted(env, &piece.root, seal)?
    } else {
        0
    };
    let mut left = Left {
        uncommitted,
        ..Left::default()
    };
    if let Some(branch) = &piece.branch
        && let Some(tip) = git::tip(env, origin, branch)
    {
        let into = git::current_branch(env, origin).unwrap_or_else(|| "HEAD".to_owned());
        let base = git::head(env, origin)?;
        let commits = git::ahead(env, origin, &tip, &base);
        if commits > 0 {
            (tip, base).hash(seal);
            left.ahead = Some(Ahead {
                commits,
                branch: branch.clone(),
                into,
            });
        }
    }
    Ok(left)
}

/// O que falta mesclar de um worktree: as mudanças não commitadas, enquanto a pasta existe, e os
/// commits da branch que a branch atual da origem não tem.
fn git_left(env: &[(OsString, OsString)], piece: &IsolatedPiece, origin: &Path) -> Left {
    let mut left = Left::default();
    let Some(branch) = piece.branch.clone() else {
        return left;
    };
    if piece.checkout.is_some() && piece.root.is_dir() {
        left.uncommitted = git::uncommitted(env, &piece.root).map_or(0, |files| files.len());
    }
    if git::branch_exists(env, origin, &branch) {
        let into = git::current_branch(env, origin).unwrap_or_else(|| "HEAD".to_owned());
        let ahead = git::ahead(env, origin, &branch, &into);
        if ahead > 0 {
            left.ahead = Some(Ahead {
                commits: ahead,
                branch,
                into,
            });
        }
    }
    left
}

/// Recolhe a cópia viva da thread e, com `discard`, descarta o trabalho não mesclado: as branches
/// e as linhas do tempo das peças. Sem `discard`, só o que já foi mesclado sai. Devolve os avisos
/// para a pessoa. Uma thread com turno aberto de reserva viva trabalha na cópia, e nada sai:
/// volta o [`trama_db::DbError::ThreadRunning`].
async fn remove(
    inner: &Arc<Inner>,
    isolation: &Isolation,
    (discard, seen): (bool, Option<Timestamp>),
) -> Result<Vec<String>, RuntimeError> {
    check_removal(inner, isolation, seen).await?;
    remove_checked(inner, isolation, (discard, seen)).await
}

async fn check_removal(
    inner: &Inner,
    isolation: &Isolation,
    seen: Option<Timestamp>,
) -> Result<(), RuntimeError> {
    if isolation.is_live() {
        refuse_working(inner, isolation.thread, seen).await?;
        removing(inner, isolation).await?;
    }
    Ok(())
}

async fn remove_checked(
    inner: &Arc<Inner>,
    isolation: &Isolation,
    (discard, seen): (bool, Option<Timestamp>),
) -> Result<Vec<String>, RuntimeError> {
    let env = git::environment(inner.home.as_deref());
    let origins = origins(inner, isolation).await?;
    let mut notices = Vec::new();
    if isolation.is_live() {
        remove_copy(
            inner,
            isolation,
            (discard, seen),
            (&env, &origins),
            &mut notices,
        )
        .await?;
    }
    let left = unmerged(inner, &without_checkouts(isolation)).await?;
    for (piece, origin) in isolation.pieces.iter().zip(&origins) {
        if discard || !left.has(&piece.label) {
            release(inner, piece, origin, &env, discard).await;
        }
    }
    if !discard && !left.is_empty() {
        notices.push(
            "o trabalho não mesclado ficou guardado na branch ou no Trama: \
             `trama thread merge` ainda o leva à pasta original"
                .to_owned(),
        );
    }
    Ok(notices)
}

/// Syncs the copy, snapshots uncommitted changes unless discarding, and removes the copy.
async fn remove_copy(
    inner: &Arc<Inner>,
    isolation: &Isolation,
    (discard, seen): (bool, Option<Timestamp>),
    (env, origins): (&[(OsString, OsString)], &[PathBuf]),
    notices: &mut Vec<String>,
) -> Result<(), RuntimeError> {
    let thread = isolation.thread;
    inner.terminals.stop_agent_commands(Some(thread)).await;
    sync_isolations(inner, std::slice::from_ref(isolation)).await;
    if !discard {
        snapshot(isolation, env, notices).await?;
    }
    // A conferência do turno e o recolhimento no banco vão na mesma transação.
    if !inner
        .db
        .run(move |db| db.drop_isolation(thread, seen))
        .await?
    {
        return Err(working(thread));
    }
    inner.terminals.forget_thread(thread);
    let (pieces, env, root, origins) = (
        isolation.pieces.clone(),
        env.to_vec(),
        isolation.root.clone(),
        origins.to_vec(),
    );
    let checkouts = inner.instance.dir().join("checkouts");
    tokio::task::spawn_blocking(move || {
        for (piece, origin) in pieces.iter().zip(&origins).rev() {
            if piece.removed_at.is_none() && piece.kind == IsolationKind::Git {
                let _ = git::remove_worktree(&env, origin, &piece.root);
            }
        }
        let _ = std::fs::remove_dir_all(&root);
        remove_empty_parents(&root, &checkouts);
    })
    .await
    .map_err(|_| RuntimeError::Stopped)
}

/// A recusa de recolher a cópia de uma thread que trabalha nela agora.
fn working(thread: ThreadId) -> RuntimeError {
    RuntimeError::Db(trama_db::DbError::ThreadRunning {
        thread: thread.to_string(),
    })
}

/// Recusa antes de mexer no disco quando a thread tem um turno aberto de reserva viva ou recebeu
/// um prompt depois de `seen`, o último que quem recolhe viu; o recolhimento no banco confere de
/// novo, na mesma transação em que recolhe.
async fn refuse_working(
    inner: &Inner,
    thread: ThreadId,
    seen: Option<Timestamp>,
) -> Result<(), RuntimeError> {
    let changed = inner
        .db
        .run(
            move |db| Ok(db.thread_working(thread)? || db.thread(thread)?.last_prompted_at != seen),
        )
        .await?;
    if changed {
        return Err(working(thread));
    }
    Ok(())
}

/// Solta o que guarda o trabalho da peça: a branch, só mesclada sem `force`, ou a linha do tempo.
async fn release(
    inner: &Inner,
    piece: &trama_db::IsolatedPiece,
    origin: &Path,
    env: &[(OsString, OsString)],
    force: bool,
) {
    match piece.kind {
        IsolationKind::Git => {
            if let Some(branch) = &piece.branch {
                git::delete_branch(env, origin, branch, force);
            }
        }
        IsolationKind::Timeline => {
            if let Some(timeline) = piece.timeline {
                let archived = inner
                    .db
                    .run(move |db| db.archive_timeline(timeline).map(|_| ()))
                    .await;
                if let Err(error) = archived {
                    tracing::debug!(%error, "the timeline of the copy stayed alive");
                }
            }
        }
    }
}

/// A cópia com as peças já sem checkout, como depois do recolhimento.
fn without_checkouts(isolation: &Isolation) -> Isolation {
    let mut gone = isolation.clone();
    for piece in &mut gone.pieces {
        piece.checkout = None;
    }
    gone
}

/// A pasta de origem de cada peça, na ordem das peças, numa leitura só.
pub(super) async fn origins(
    inner: &Inner,
    isolation: &Isolation,
) -> Result<Vec<PathBuf>, RuntimeError> {
    let ids: Vec<_> = isolation.pieces.iter().map(|piece| piece.origin).collect();
    inner.db.run(move |db| db.checkout_roots(&ids)).await
}

/// Commita na branch de cada worktree vivo o que ainda não foi commitado.
async fn snapshot(
    isolation: &Isolation,
    env: &[(OsString, OsString)],
    notices: &mut Vec<String>,
) -> Result<(), RuntimeError> {
    for piece in &isolation.pieces {
        if piece.kind != IsolationKind::Git || piece.checkout.is_none() || !piece.root.is_dir() {
            continue;
        }
        let (env, dir) = (env.to_vec(), piece.root.clone());
        let committed = tokio::task::spawn_blocking(move || {
            let files = git::uncommitted(&env, &dir)?;
            if files.is_empty() {
                return Ok(false);
            }
            git::commit_all(&env, &dir, SNAPSHOT).map(|()| true)
        })
        .await
        .map_err(|_| RuntimeError::Stopped)?;
        match committed {
            Ok(true) => notices.push(format!(
                "as mudanças não commitadas de {} viraram um commit na branch {}",
                piece.root.display(),
                piece.branch.as_deref().unwrap_or_default()
            )),
            Ok(false) => {}
            Err(reason) => {
                return Err(RuntimeError::IsolationRefused {
                    thread: isolation.thread,
                    reason: format!(
                        "as mudanças não commitadas de {} não puderam ser guardadas: {reason}",
                        piece.root.display()
                    ),
                });
            }
        }
    }
    Ok(())
}

/// Dispara o `WorktreeRemove` de cada peça viva; um hook que recusa para o recolhimento.
async fn removing(inner: &Inner, isolation: &Isolation) -> Result<(), RuntimeError> {
    let thread = isolation.thread;
    let workspace_root = inner
        .db
        .run({
            let origin = isolation.origin;
            move |db| {
                let checkout = db.checkout(origin)?;
                db.workspace_root(checkout.workspace_id)
            }
        })
        .await?;
    let (events, _ignored) = mpsc::unbounded_channel::<TurnEvent>();
    let hooks = crate::turn_end::thread_hooks(
        inner,
        thread,
        (isolation.root.clone(), workspace_root.as_deref()),
        events,
    )
    .await?;
    let Some(hooks) = hooks.hooks else {
        return Ok(());
    };
    for piece in isolation
        .pieces
        .iter()
        .filter(|piece| piece.checkout.is_some())
    {
        let mut fields = Map::new();
        fields.insert(
            "worktree_path".to_owned(),
            piece.root.display().to_string().into(),
        );
        let firing = Firing {
            event: HookEvent::WorktreeRemove,
            subject: None,
            aliases: Vec::new(),
            fields,
        };
        let outcome = hooks.fire(&firing, &CancellationToken::new()).await;
        if let Some(refusal) = outcome.refusal {
            return Err(RuntimeError::IsolationRefused {
                thread,
                reason: format!(
                    "um hook WorktreeRemove recusou a remoção de {}: {}",
                    piece.root.display(),
                    refusal.reason
                ),
            });
        }
    }
    Ok(())
}

/// Por que a cópia está fora de uso (K19): a thread arquivada ou sem turno há
/// `workspace.isolated_idle_days` dias; `None` quando ela está em uso.
fn idle_reason(
    found: &Thread,
    isolation: &Isolation,
    settings: &IsolationSettings,
    now: Timestamp,
) -> Option<String> {
    let last = isolation
        .created_at
        .max(found.last_prompted_at.unwrap_or(isolation.created_at));
    let idle_ms = now.as_millis().saturating_sub(last.as_millis());
    let limit_ms = i64::try_from(settings.idle_days)
        .unwrap_or(i64::MAX)
        .saturating_mul(24 * 60 * 60 * 1000);
    if found.archived {
        Some("a thread está arquivada".to_owned())
    } else if idle_ms >= limit_ms {
        Some(format!(
            "a thread está sem turno há {} dia(s) ou mais",
            settings.idle_days
        ))
    } else {
        None
    }
}

/// Apaga as pastas vazias acima da cópia: a da thread na instância e a `<repo>-wt` ao lado.
fn remove_empty_parents(root: &Path, checkouts: &Path) {
    for parent in root.ancestors().skip(1) {
        if parent == checkouts || !parent.starts_with(checkouts) && !is_beside(parent) {
            break;
        }
        if std::fs::remove_dir(parent).is_err() {
            break;
        }
    }
}

/// Se a pasta é uma das gerenciadas ao lado: a `<repo>-wt` ou a `.trama-wt`.
fn is_beside(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with("-wt"))
}

/// O tamanho da pasta, sem seguir links.
fn size_of(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(metadata) if metadata.is_dir() => size_of(&entry.path()),
            Ok(metadata) => metadata.len(),
            Err(_) => 0,
        })
        .sum()
}

impl Runtime {
    /// Os checkouts isolados vivos e as threads deles, pelo id, em duas leituras.
    async fn live_with_threads(
        &self,
    ) -> Result<(Vec<Isolation>, HashMap<ThreadId, Thread>), RuntimeError> {
        self.inner
            .db
            .run(|db| {
                let isolations = db.live_isolations()?;
                let ids: Vec<ThreadId> = isolations
                    .iter()
                    .map(|isolation| isolation.thread)
                    .collect();
                Ok((isolations, db.threads_by_id(&ids)?))
            })
            .await
    }

    /// Arquiva a thread (K13): recolhe a cópia, se ela tem uma, e a marca como arquivada. O
    /// trabalho não mesclado fica na branch ou no Trama. Devolve os avisos para a pessoa.
    ///
    /// Uma thread com um turno aberto de reserva viva trabalha na cópia agora: o arquivamento
    /// é recusado com [`trama_db::DbError::ThreadRunning`], e nada muda.
    pub async fn archive_thread(&self, thread: ThreadId) -> Result<Vec<String>, RuntimeError> {
        let _lock = super::lock_checkout(&self.inner, thread)?;
        let (isolation, found) = self
            .inner
            .db
            .run(move |db| Ok((db.isolation(thread)?, db.thread(thread)?)))
            .await?;
        let live = isolation.filter(Isolation::is_live);
        if found.archived && live.is_none() {
            return Ok(Vec::new());
        }
        let notices = match live {
            Some(isolation) => {
                remove(&self.inner, &isolation, (false, found.last_prompted_at)).await?
            }
            None => Vec::new(),
        };
        self.inner
            .db
            .write(thread, move |db, version| {
                db.set_archived(thread, true, version)
            })
            .await?;
        // The checkout may be gone: its terminals go with it, as the reference cancels the shells
        // that use a removed mount.
        self.inner.terminals.stop_agent_commands(Some(thread)).await;
        self.inner.terminals.forget_thread(thread);
        self.inner
            .events
            .send(crate::InstanceEvent::ThreadArchived { thread });
        Ok(notices)
    }

    /// Apaga a thread como [`Runtime::delete_thread`], com a cópia dela e as dos forks dela. Uma
    /// thread, ou um fork dela, com trabalho não mesclado só é apagada com `discard`, que descarta a branch e a linha do tempo da cópia;
    /// sem ele, volta [`RuntimeError::UnmergedWork`] com o que se perderia (K13).
    pub async fn delete_thread_with(
        &self,
        thread: ThreadId,
        discard: bool,
    ) -> Result<(), RuntimeError> {
        let discard = if discard {
            Discard::All
        } else {
            Discard::Nothing
        };
        self.delete_family(thread, discard).await
    }

    /// Deletes the thread as [`Runtime::delete_thread_with`] with `discard`, but discards only the
    /// unmerged work that the list with `seal` showed (#161). If that work changed, nothing is
    /// deleted and [`RuntimeError::UnmergedWork`] comes back with the new list. The check runs
    /// under the checkout locks, again right before the copies go, so no change of the runtime
    /// fits between the check and the removal.
    pub async fn delete_thread_seen(
        &self,
        thread: ThreadId,
        seal: UnmergedSeal,
    ) -> Result<(), RuntimeError> {
        self.delete_family(thread, Discard::Seen(seal)).await
    }

    async fn delete_family(&self, thread: ThreadId, discard: Discard) -> Result<(), RuntimeError> {
        // The forks go with the thread, each with its own copy (L43): every copy is checked
        // before any is removed, so a refusal leaves them all.
        let before = self
            .inner
            .db
            .run(move |db| db.family_isolations(thread))
            .await?
            .threads;
        let locks = before
            .iter()
            .map(|&id| super::lock_checkout(&self.inner, id))
            .collect::<Result<Vec<_>, _>>()?;
        let family = self
            .inner
            .db
            .run(move |db| db.family_isolations(thread))
            .await?;
        if family.threads != before {
            return Err(trama_db::DbError::ThreadFamilyChanged {
                thread: thread.to_string(),
            }
            .into());
        }
        let copies: Vec<_> = family
            .checkouts
            .iter()
            .map(|(copy, _)| copy.clone())
            .collect();
        if discard != Discard::All {
            inspect_losses(&self.inner, &copies)
                .await?
                .confirm(thread, discard)?;
        }
        for (isolation, seen) in &family.checkouts {
            check_removal(&self.inner, isolation, *seen).await?;
        }
        // Hooks can change the work even when the first inspection found nothing.
        let inspection = inspect_delete(&self.inner, thread, &copies, discard).await?;
        let runtime = self.clone();
        tokio::spawn(async move {
            let _locks = locks;
            let deleted = runtime
                .inner
                .db
                .run(move |db| db.delete_checked_family(thread, &family, inspection.heads.as_ref()))
                .await?;
            let Some(deleted) = deleted else {
                return Err(inspect_losses(&runtime.inner, &copies)
                    .await?
                    .refusal(thread));
            };
            runtime.clean_deleted_copies(copies, inspection.roots).await;
            runtime.forget_deleted_threads(deleted).await;
            Ok(())
        })
        .await
        .map_err(|_| RuntimeError::Stopped)?
    }

    async fn clean_deleted_copies(&self, copies: Vec<Isolation>, roots: Vec<PathBuf>) {
        for copy in &copies {
            self.inner.terminals.forget_thread(copy.thread);
        }
        let env = git::environment(self.inner.home.as_deref());
        let checkouts = self.inner.instance.dir().join("checkouts");
        if let Err(error) = tokio::task::spawn_blocking(move || {
            let mut roots = roots.iter();
            for copy in copies {
                let pieces: Vec<_> = copy.pieces.iter().zip(roots.by_ref()).collect();
                for (piece, origin) in pieces.into_iter().rev() {
                    if piece.kind != IsolationKind::Git {
                        continue;
                    }
                    if piece.checkout.is_some()
                        && let Err(error) = git::remove_worktree(&env, origin, &piece.root)
                    {
                        tracing::warn!(%error, "a deleted thread left its Git worktree behind");
                        continue;
                    }
                    if let Some(branch) = &piece.branch {
                        git::delete_branch(&env, origin, branch, true);
                    }
                }
                if copy.is_live() {
                    let _ = std::fs::remove_dir_all(&copy.root);
                    remove_empty_parents(&copy.root, &checkouts);
                }
            }
        })
        .await
        {
            tracing::warn!(%error, "a deleted thread's checkout cleanup did not finish");
        }
    }

    /// Os checkouts isolados vivos da instância (K19), com o tamanho, medido agora, o último
    /// turno e o que falta mesclar.
    pub async fn isolated_checkouts(&self) -> Result<Vec<CheckoutListing>, RuntimeError> {
        let (isolations, mut threads) = self.live_with_threads().await?;
        let lefts = unmerged_all(&self.inner, &isolations).await?;
        let mut listed = Vec::new();
        for (isolation, left) in isolations.into_iter().zip(lefts) {
            let thread = isolation.thread;
            let Some(found) = threads.remove(&thread) else {
                continue;
            };
            let root = isolation.root.clone();
            let size = tokio::task::spawn_blocking(move || size_of(&root))
                .await
                .unwrap_or(0);
            listed.push(CheckoutListing {
                thread,
                title: found.title,
                archived: found.archived,
                root: isolation.root.clone(),
                branches: isolation
                    .pieces
                    .iter()
                    .filter_map(|piece| Some((piece.label.clone(), piece.branch.clone()?)))
                    .collect(),
                size,
                last_turn: found.last_prompted_at,
                unmerged: left,
            });
        }
        Ok(listed)
    }

    /// The copies [`Runtime::prune_checkouts`] may remove, with why and what it saw of the thread:
    /// the idle ones, without the copies of the forks that are not archived (L47).
    async fn idle_copies(&self) -> Result<Vec<IdleCopy>, RuntimeError> {
        let (isolations, mut threads) = self.live_with_threads().await?;
        let forks = self.inner.db.run(|db| db.fork_threads()).await?;
        let workspaces: Vec<WorkspaceId> =
            threads.values().map(|found| found.workspace_id).collect();
        let roots = self
            .inner
            .db
            .run(move |db| db.workspace_roots(&workspaces))
            .await?;
        let now = self.inner.clock.now();
        let mut idle = Vec::new();
        for isolation in isolations {
            let Some(found) = threads.remove(&isolation.thread) else {
                continue;
            };
            if !found.archived && forks.contains(&isolation.thread) {
                continue;
            }
            let workspace_root = roots.get(&found.workspace_id).cloned().flatten();
            let settings =
                IsolationSettings::read(&self.inner.live_settings(workspace_root.as_deref())?)?;
            if let Some(reason) = idle_reason(&found, &isolation, &settings, now) {
                idle.push((isolation, reason, (found.last_prompted_at, found.archived)));
            }
        }
        Ok(idle)
    }

    /// Apaga os checkouts isolados fora de uso (K19): os de thread arquivada e os sem turno há
    /// `workspace.isolated_idle_days` dias. Um checkout com trabalho não mesclado fica, salvo com
    /// `discard`, que o descarta. A thread de um checkout apagado volta à pasta original.
    ///
    /// The copy of a fork that is not archived stays, idle or not (L47): a fork is always isolated
    /// from the thread it came from.
    pub async fn prune_checkouts(&self, discard: bool) -> Result<Vec<Pruned>, RuntimeError> {
        let idle = self.idle_copies().await?;
        let copies: Vec<Isolation> = idle
            .iter()
            .map(|(isolation, ..)| isolation.clone())
            .collect();
        let lefts = unmerged_all(&self.inner, &copies).await?;
        let mut pruned = Vec::new();
        for ((isolation, reason, observed), left) in idle.into_iter().zip(lefts) {
            let mut removed = left.is_empty() || discard;
            if removed {
                match prune_copy(&self.inner, &isolation, discard, observed).await {
                    Ok(dropped) => removed = dropped,
                    // Um turno que abriu depois da conta trabalha na cópia: ela fica.
                    Err(RuntimeError::Db(trama_db::DbError::ThreadRunning { .. })) => {
                        removed = false;
                    }
                    Err(error) => return Err(error),
                }
            }
            pruned.push(Pruned {
                thread: isolation.thread,
                root: isolation.root.clone(),
                reason,
                removed,
                unmerged: left,
            });
        }
        Ok(pruned)
    }
}

/// An idle copy, why it is idle, and the last prompt and the archiving of its thread.
type IdleCopy = (Isolation, String, (Option<Timestamp>, bool));

async fn prune_copy(
    inner: &Arc<Inner>,
    isolation: &Isolation,
    discard: bool,
    (seen, archived): (Option<Timestamp>, bool),
) -> Result<bool, RuntimeError> {
    let thread = isolation.thread;
    let Some(_lock) = super::try_checkout_lock(inner, thread)? else {
        return Ok(false);
    };
    let (current, current_archived) = inner
        .db
        .run(move |db| {
            let current = db.isolation(thread)?;
            let current_archived = current.is_some() && db.thread(thread)?.archived;
            Ok((current, current_archived))
        })
        .await?;
    if current.as_ref() != Some(isolation) || current_archived != archived {
        return Ok(false);
    }
    remove(inner, isolation, (discard, seen)).await?;
    Ok(true)
}

#[cfg(test)]
#[path = "teardown_tests.rs"]
mod tests;
