//! O recolhimento da cópia (K13 e K19): arquivar, apagar, listar e limpar os checkouts isolados,
//! e o sync das peças pela linha do tempo em volta do turno de provider.
//!
//! Recolher sincroniza a cópia, dispara o `WorktreeRemove`, tira os worktrees e as montagens e
//! apaga a pasta; a thread volta ao checkout de origem. O trabalho não mesclado fica na branch ou
//! na linha do tempo, salvo com `--discard`. Um worktree com mudanças não commitadas ganha antes
//! um commit na branch dele, para nada se perder com a pasta.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Map;
use tokio::sync::mpsc;
use trama_core::{HookEvent, ThreadId, Timestamp};
use trama_db::{Isolation, IsolationKind, SyncWarning};
use trama_hooks::Firing;
use trama_llm::CancellationToken;

use super::{IsolationSettings, git};
use crate::runtime::Inner;
use crate::{Runtime, RuntimeError, TurnEvent};

/// A mensagem do commit que guarda as mudanças não commitadas de um worktree que sai.
const SNAPSHOT: &str = "trama: guarda as mudanças não commitadas do checkout isolado";

/// O trabalho de uma cópia que ainda não chegou à pasta original.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unmerged {
    /// Uma linha por peça com trabalho fora da origem, em PT-BR.
    pub lines: Vec<String>,
}

impl Unmerged {
    pub const fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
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
            let Some(isolation) = db.isolation(thread)? else {
                return Ok(Vec::new());
            };
            let mut warnings = Vec::new();
            for piece in isolation.pieces {
                if piece.kind == IsolationKind::Timeline
                    && let Some(checkout) = piece.checkout
                {
                    match db.sync_only(checkout) {
                        Ok(synced) => warnings.extend(synced.warnings),
                        Err(error) => warnings.push(SyncWarning::RepositorySkipped {
                            checkout,
                            reason: error.to_string(),
                        }),
                    }
                }
            }
            Ok(warnings)
        })
        .await;
    synced.unwrap_or_else(|error| {
        tracing::warn!(%error, "the isolated checkout did not sync");
        Vec::new()
    })
}

/// O trabalho da cópia que ainda não chegou à origem, peça por peça, depois de um sync das peças
/// sem git.
async fn unmerged(inner: &Inner, isolation: &Isolation) -> Result<Unmerged, RuntimeError> {
    sync_copies(inner, isolation.thread).await;
    let env = git::environment(inner.home.as_deref());
    let mut lines = Vec::new();
    for piece in &isolation.pieces {
        let place = if piece.label.is_empty() {
            ".".to_owned()
        } else {
            piece.label.clone()
        };
        match piece.kind {
            IsolationKind::Git => {
                let Some(branch) = piece.branch.clone() else {
                    continue;
                };
                let origin = inner
                    .db
                    .run({
                        let origin = piece.origin;
                        move |db| Ok(db.checkout(origin)?.root)
                    })
                    .await?;
                let (env, dir) = (env.clone(), piece.root.clone());
                let live = piece.checkout.is_some();
                let found = tokio::task::spawn_blocking(move || {
                    let mut found = Vec::new();
                    if live && dir.is_dir() {
                        let files = git::uncommitted(&env, &dir).unwrap_or_default();
                        if !files.is_empty() {
                            found.push(format!(
                                "{place}: {} arquivo(s) com mudança não commitada no worktree",
                                files.len()
                            ));
                        }
                    }
                    if git::branch_exists(&env, &origin, &branch) {
                        let into =
                            git::current_branch(&env, &origin).unwrap_or_else(|| "HEAD".to_owned());
                        let ahead = git::ahead(&env, &origin, &branch, &into);
                        if ahead > 0 {
                            found.push(format!(
                                "{place}: {ahead} commit(s) na branch {branch} que {into} não tem"
                            ));
                        }
                    }
                    found
                })
                .await
                .unwrap_or_default();
                lines.extend(found);
            }
            IsolationKind::Timeline => {
                let (thread, label) = (isolation.thread, piece.label.clone());
                let pending = inner
                    .db
                    .run(move |db| db.timeline_unmerged(thread, &label))
                    .await?;
                if pending {
                    lines.push(format!(
                        "{place}: edições da cópia que a pasta original ainda não tem"
                    ));
                }
            }
        }
    }
    Ok(Unmerged { lines })
}

/// Recolhe a cópia viva da thread e, com `discard`, descarta o trabalho não mesclado: as branches
/// e as linhas do tempo das peças. Sem `discard`, só o que já foi mesclado sai. Devolve os avisos
/// para a pessoa. Uma thread com turno aberto de reserva viva trabalha na cópia, e nada sai:
/// volta o [`trama_db::DbError::ThreadRunning`].
async fn remove(
    inner: &Arc<Inner>,
    isolation: &Isolation,
    discard: bool,
) -> Result<Vec<String>, RuntimeError> {
    let env = git::environment(inner.home.as_deref());
    let origins = origins(inner, isolation).await?;
    let mut notices = Vec::new();
    if isolation.is_live() {
        refuse_working(inner, isolation.thread).await?;
        remove_copy(inner, isolation, discard, (&env, &origins), &mut notices).await?;
    }
    let left = unmerged(inner, &without_checkouts(isolation)).await?;
    for (piece, origin) in isolation.pieces.iter().zip(&origins) {
        if discard || !pending(&left, &piece.label) {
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

/// Sincroniza a cópia, guarda as mudanças não commitadas (sem `discard`), dispara o
/// `WorktreeRemove`, tira a cópia do banco e apaga os worktrees e as pastas.
async fn remove_copy(
    inner: &Arc<Inner>,
    isolation: &Isolation,
    discard: bool,
    (env, origins): (&[(OsString, OsString)], &[PathBuf]),
    notices: &mut Vec<String>,
) -> Result<(), RuntimeError> {
    let thread = isolation.thread;
    sync_copies(inner, thread).await;
    if !discard {
        snapshot(isolation, env, notices).await?;
    }
    removing(inner, isolation).await?;
    // A conferência do turno e o recolhimento no banco vão na mesma transação.
    if !inner.db.run(move |db| db.drop_isolation(thread)).await? {
        return Err(working(thread));
    }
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

/// Recusa antes de mexer no disco quando a thread tem um turno aberto de reserva viva; o
/// recolhimento no banco confere de novo, na mesma transação em que recolhe.
async fn refuse_working(inner: &Inner, thread: ThreadId) -> Result<(), RuntimeError> {
    if inner.db.run(move |db| db.thread_working(thread)).await? {
        return Err(working(thread));
    }
    Ok(())
}

/// Se a peça com o rótulo tem trabalho não mesclado.
fn pending(left: &Unmerged, label: &str) -> bool {
    let place = if label.is_empty() { "." } else { label };
    left.lines
        .iter()
        .any(|line| line.starts_with(&format!("{place}:")))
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

/// A pasta de origem de cada peça, na ordem das peças.
async fn origins(inner: &Inner, isolation: &Isolation) -> Result<Vec<PathBuf>, RuntimeError> {
    let ids: Vec<_> = isolation.pieces.iter().map(|piece| piece.origin).collect();
    inner
        .db
        .run(move |db| {
            ids.iter()
                .map(|id| Ok(db.checkout(*id)?.root))
                .collect::<Result<Vec<_>, _>>()
        })
        .await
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
    /// Arquiva a thread (K13): recolhe a cópia, se ela tem uma, e a marca como arquivada. O
    /// trabalho não mesclado fica na branch ou no Trama. Devolve os avisos para a pessoa.
    pub async fn archive_thread(&self, thread: ThreadId) -> Result<Vec<String>, RuntimeError> {
        let isolation = self.inner.db.run(move |db| db.isolation(thread)).await?;
        let notices = match isolation.filter(Isolation::is_live) {
            Some(isolation) => remove(&self.inner, &isolation, false).await?,
            None => Vec::new(),
        };
        self.inner
            .db
            .write(thread, move |db, version| {
                db.set_archived(thread, true, version)
            })
            .await?;
        Ok(notices)
    }

    /// Apaga a thread como [`Runtime::delete_thread`], com a cópia dela. Uma thread com trabalho
    /// não mesclado só é apagada com `discard`, que descarta a branch e a linha do tempo da cópia;
    /// sem ele, volta [`RuntimeError::UnmergedWork`] com o que se perderia (K13).
    pub async fn delete_thread_with(
        &self,
        thread: ThreadId,
        discard: bool,
    ) -> Result<(), RuntimeError> {
        let isolation = self.inner.db.run(move |db| db.isolation(thread)).await?;
        if let Some(isolation) = isolation {
            refuse_working(&self.inner, thread).await?;
            let left = unmerged(&self.inner, &isolation).await?;
            if !left.is_empty() && !discard {
                return Err(RuntimeError::UnmergedWork {
                    thread,
                    lost: left.lines,
                });
            }
            remove(&self.inner, &isolation, true).await?;
        }
        self.delete_thread_alone(thread).await
    }

    /// Os checkouts isolados vivos da instância (K19), com o tamanho, medido agora, o último
    /// turno e o que falta mesclar.
    pub async fn isolated_checkouts(&self) -> Result<Vec<CheckoutListing>, RuntimeError> {
        let isolations = self.inner.db.run(|db| db.live_isolations()).await?;
        let mut listed = Vec::new();
        for isolation in isolations {
            let thread = isolation.thread;
            let found = self.inner.db.run(move |db| db.thread(thread)).await?;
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
                unmerged: unmerged(&self.inner, &isolation).await?,
            });
        }
        Ok(listed)
    }

    /// Apaga os checkouts isolados fora de uso (K19): os de thread arquivada e os sem turno há
    /// `workspace.isolated_idle_days` dias. Um checkout com trabalho não mesclado fica, salvo com
    /// `discard`, que o descarta. A thread de um checkout apagado volta à pasta original.
    pub async fn prune_checkouts(&self, discard: bool) -> Result<Vec<Pruned>, RuntimeError> {
        let isolations = self.inner.db.run(|db| db.live_isolations()).await?;
        let now = self.inner.clock.now();
        let mut pruned = Vec::new();
        for isolation in isolations {
            let thread = isolation.thread;
            let (found, workspace_root) = self
                .inner
                .db
                .run(move |db| {
                    let found = db.thread(thread)?;
                    let root = db.workspace_root(found.workspace_id)?;
                    Ok((found, root))
                })
                .await?;
            let settings =
                IsolationSettings::read(&self.inner.live_settings(workspace_root.as_deref())?)?;
            let last = found.last_prompted_at.unwrap_or(isolation.created_at);
            let idle_ms = now.as_millis().saturating_sub(last.as_millis());
            let limit_ms = i64::try_from(settings.idle_days)
                .unwrap_or(i64::MAX)
                .saturating_mul(24 * 60 * 60 * 1000);
            let reason = if found.archived {
                "a thread está arquivada".to_owned()
            } else if idle_ms >= limit_ms {
                format!(
                    "a thread está sem turno há {} dia(s) ou mais",
                    settings.idle_days
                )
            } else {
                continue;
            };
            let left = unmerged(&self.inner, &isolation).await?;
            let mut removed = left.is_empty() || discard;
            if removed {
                match remove(&self.inner, &isolation, discard).await {
                    Ok(_) => {}
                    // Um turno que abriu depois da conta trabalha na cópia: ela fica.
                    Err(RuntimeError::Db(trama_db::DbError::ThreadRunning { .. })) => {
                        removed = false;
                    }
                    Err(error) => return Err(error),
                }
            }
            pruned.push(Pruned {
                thread,
                root: isolation.root.clone(),
                reason,
                removed,
                unmerged: left,
            });
        }
        Ok(pruned)
    }
}
