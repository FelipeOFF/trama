//! O merge da cópia de volta na pasta original (K11 e K17), peça por peça: um `git merge --no-ff`
//! da branch da thread na branch atual da origem, ou o `merge_timeline` da linha do tempo, com os
//! arquivos que os dois lados mexeram e os avisos do merge.

use std::fmt::Write as _;
use std::path::PathBuf;

use trama_core::{CheckoutId, ThreadId};
use trama_db::{IsolatedPiece, Isolation, IsolationKind, MergeWarning};

use super::git::{self, Merging};
use crate::{Runtime, RuntimeError};

/// O resultado do merge de uma thread isolada.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MergeReport {
    pub thread: ThreadId,
    /// Uma entrada por peça da cópia, a raiz primeiro.
    pub pieces: Vec<PieceMerge>,
}

/// O merge de uma peça.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PieceMerge {
    /// Onde a peça fica na cópia: vazio na raiz, o caminho do repositório ou o apelido.
    pub label: String,
    /// A pasta de origem, onde o merge escreveu.
    pub origin: PathBuf,
    pub outcome: PieceOutcome,
}

/// Como terminou o merge de uma peça.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PieceOutcome {
    /// O merge pelo git.
    Git { branch: String, merge: GitMerge },
    /// O merge pela linha do tempo: os arquivos que os dois lados mudaram e os avisos.
    Timeline {
        both: Vec<PathBuf>,
        warnings: Vec<MergeWarning>,
    },
    /// O merge da peça não rodou.
    Failed { reason: String },
}

/// Como terminou o merge pelo git.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GitMerge {
    /// A branch entrou com um commit de merge.
    Merged,
    /// A branch não tinha nada que a origem não tivesse.
    UpToDate,
    /// O worktree tem mudanças não commitadas: o merge não rodou, e o agente precisa commitar.
    Uncommitted { files: Vec<String> },
    /// O merge parou nos conflitos, como o git deixa.
    Conflict { files: Vec<PathBuf> },
}

impl MergeReport {
    /// Se alguma peça não mesclou inteira: um conflito, mudanças não commitadas ou uma falha.
    pub fn incomplete(&self) -> bool {
        self.pieces.iter().any(|piece| {
            matches!(
                piece.outcome,
                PieceOutcome::Failed { .. }
                    | PieceOutcome::Git {
                        merge: GitMerge::Uncommitted { .. } | GitMerge::Conflict { .. },
                        ..
                    }
            )
        })
    }

    /// O resultado para o agente, em inglês.
    pub(crate) fn for_agent(&self) -> String {
        let mut text = String::new();
        for piece in &self.pieces {
            let folder = super::PieceLabel::of(&piece.label);
            let _ = write!(text, "- `{folder}` into {}: ", piece.origin.display());
            match &piece.outcome {
                PieceOutcome::Git { branch, merge } => match merge {
                    GitMerge::Merged => {
                        let _ =
                            writeln!(text, "merged branch `{branch}` with `git merge --no-ff`.");
                    }
                    GitMerge::UpToDate => {
                        let _ = writeln!(text, "branch `{branch}` had nothing new to merge.");
                    }
                    GitMerge::Uncommitted { files } => {
                        let _ = writeln!(
                            text,
                            "not merged: the worktree has uncommitted changes ({}). Commit them on \
                             `{branch}` and merge again.",
                            files.join(", ")
                        );
                    }
                    GitMerge::Conflict { files } => {
                        let _ = writeln!(
                            text,
                            "the merge of `{branch}` stopped on conflicts in {}; the original has \
                             the conflict markers and the merge in progress.",
                            joined(files)
                        );
                    }
                },
                PieceOutcome::Timeline { both, warnings } => {
                    text.push_str("merged.");
                    if !both.is_empty() {
                        let _ = write!(
                            text,
                            " Both sides changed {}: the edits were joined without conflict \
                             markers, so review them.",
                            joined(both)
                        );
                    }
                    for warning in warnings {
                        let _ = write!(text, " {}", warning_for_agent(warning));
                    }
                    text.push('\n');
                }
                PieceOutcome::Failed { reason } => {
                    let _ = writeln!(text, "not merged: {reason}");
                }
            }
        }
        text.trim_end().to_owned()
    }

    /// O resultado para a pessoa, em PT-BR, uma linha por peça e por aviso.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for piece in &self.pieces {
            let place = if piece.label.is_empty() {
                piece.origin.display().to_string()
            } else {
                format!("{} ({})", piece.label, piece.origin.display())
            };
            match &piece.outcome {
                PieceOutcome::Git { branch, merge } => lines.push(match merge {
                    GitMerge::Merged => format!("{place}: a branch {branch} entrou com git merge --no-ff"),
                    GitMerge::UpToDate => format!("{place}: a branch {branch} não tinha nada novo"),
                    GitMerge::Uncommitted { files } => format!(
                        "{place}: o merge não rodou, porque o worktree tem mudanças não commitadas: {}",
                        files.join(", ")
                    ),
                    GitMerge::Conflict { files } => format!(
                        "{place}: o merge da branch {branch} parou em conflito em {}; o git deixou os marcadores e o merge em andamento",
                        joined(files)
                    ),
                }),
                PieceOutcome::Timeline { both, warnings } => {
                    lines.push(format!("{place}: as edições da cópia entraram"));
                    if !both.is_empty() {
                        lines.push(format!(
                            "{place}: os dois lados mexeram em {}; as edições se juntaram sem marcador, revise",
                            joined(both)
                        ));
                    }
                    for warning in warnings {
                        lines.push(format!("{place}: {}", warning_for_person(warning)));
                    }
                }
                PieceOutcome::Failed { reason } => {
                    lines.push(format!("{place}: o merge não rodou: {reason}"));
                }
            }
        }
        lines
    }
}

fn joined(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| format!("`{}`", path.display()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn warning_for_agent(warning: &MergeWarning) -> String {
    match warning {
        MergeWarning::NotWritable { reason, .. } => format!(
            "The original folder does not accept writes ({reason}): the merge waits in Trama and \
             reaches the disk in a later sync."
        ),
        MergeWarning::CheckoutUnavailable { .. } => "A checkout of the merge is unavailable: its \
             folder is gone, and the merge reaches it once the folder is opened again."
            .to_owned(),
        MergeWarning::Postponed { path, reason, .. } => format!(
            "`{}` was left as it was on disk ({reason}) and is written in a later sync.",
            path.display()
        ),
    }
}

fn warning_for_person(warning: &MergeWarning) -> String {
    match warning {
        MergeWarning::NotWritable { reason, .. } => format!(
            "a pasta original não aceita escrita ({reason}): o merge espera no Trama e vai para o \
             disco num sync depois"
        ),
        MergeWarning::CheckoutUnavailable { .. } => "um checkout do merge está indisponível: a \
             pasta sumiu, e o merge vai para ela quando ela for aberta de novo"
            .to_owned(),
        MergeWarning::Postponed { path, reason, .. } => format!(
            "{} ficou como estava no disco ({reason}) e vai num sync depois",
            path.display()
        ),
    }
}

impl Runtime {
    /// Mescla a cópia da thread na pasta original (K11, K17), peça por peça. Só a pedido: pelo
    /// `trama thread merge` ou pela tool `merge_checkout`. Num repositório com git, a branch da
    /// thread entra com `git merge --no-ff` na branch atual da origem, se o worktree estiver
    /// limpo; um conflito fica como o git deixa. Numa pasta sem git, a linha do tempo da cópia
    /// entra na da origem. A cópia continua viva depois do merge. O resultado do merge chega ao
    /// próximo turno do agente.
    pub async fn merge_thread(&self, thread: ThreadId) -> Result<MergeReport, RuntimeError> {
        let report = merge(&self.inner, thread).await?;
        let text = report.for_agent();
        self.inner
            .db
            .run(move |db| {
                db.push_isolation_pending(
                    thread,
                    &format!("The person merged this thread's isolated checkout:\n{text}"),
                )
            })
            .await?;
        Ok(report)
    }
}

/// O merge da cópia da thread, sem avisar o agente.
pub async fn merge(
    inner: &crate::runtime::Inner,
    thread: ThreadId,
) -> Result<MergeReport, RuntimeError> {
    merge_into(inner, thread, None).await
}

pub(super) async fn merge_into(
    inner: &crate::runtime::Inner,
    thread: ThreadId,
    parent: Option<(ThreadId, PathBuf)>,
) -> Result<MergeReport, RuntimeError> {
    let _lock = super::lock_checkout(inner, thread)?;
    let _parent_lock = parent
        .as_ref()
        .map(|(parent, _)| super::lock_checkout(inner, *parent))
        .transpose()?;
    let isolation = inner
        .db
        .run(move |db| db.isolation(thread))
        .await?
        .ok_or(RuntimeError::NotIsolated { thread })?;
    let env = git::environment(inner.home.as_deref());
    let destinations = destinations(inner, &isolation, parent).await?;
    let mut pieces = Vec::new();
    // Numa cópia viva, as peças recolhidas de uma cópia de antes ficam de fora: o merge leva só a
    // cópia de agora. Numa cópia recolhida, as peças guardam o trabalho, e o merge as leva.
    let live = isolation.is_live();
    for (piece, (destination, origin)) in isolation.pieces.into_iter().zip(destinations) {
        if live && piece.removed_at.is_some() {
            continue;
        }
        let outcome = match piece.kind {
            IsolationKind::Git => git_piece(&piece, &origin, &env).await,
            IsolationKind::Timeline => {
                let label = piece.label.clone();
                match inner
                    .db
                    .run(move |db| db.merge_isolated_into(thread, &label, destination))
                    .await
                {
                    Ok(merged) => PieceOutcome::Timeline {
                        both: merged.both,
                        warnings: merged.merged.warnings,
                    },
                    Err(error) => PieceOutcome::Failed {
                        reason: error.to_string(),
                    },
                }
            }
        };
        pieces.push(PieceMerge {
            label: piece.label,
            origin,
            outcome,
        });
    }
    let report = MergeReport { thread, pieces };
    let indicator = if report.incomplete() {
        trama_core::MergeIndicator::Failed
    } else {
        trama_core::MergeIndicator::Merged
    };
    inner
        .db
        .run(move |db| db.set_merge_indicator(thread, Some(indicator)))
        .await?;
    inner
        .events
        .send(crate::InstanceEvent::ThreadChanged { thread });
    Ok(report)
}

async fn destinations(
    inner: &crate::runtime::Inner,
    child: &Isolation,
    parent: Option<(ThreadId, PathBuf)>,
) -> Result<Vec<(Option<CheckoutId>, PathBuf)>, RuntimeError> {
    let pieces: Vec<_> = child
        .pieces
        .iter()
        .map(|piece| (piece.label.clone(), piece.origin))
        .collect();
    let origin = child.origin;
    let found = inner
        .db
        .run(move |db| {
            let mut targets = Vec::new();
            if let Some((parent, expected)) = parent {
                let record = db.thread(parent)?;
                let copy = db.isolation(parent)?.filter(Isolation::is_live);
                let current_origin = copy.as_ref().map_or(record.checkout_id, |copy| copy.origin);
                if record.archived
                    || current_origin != origin
                    || active_root(db, record.checkout_id, copy.as_ref())? != expected
                {
                    return Ok(None);
                }
                if let Some(copy) = copy {
                    for (label, origin) in &pieces {
                        let checkout = copy
                            .pieces
                            .iter()
                            .find(|piece| piece.label == *label && piece.origin == *origin)
                            .and_then(|piece| piece.checkout);
                        let Some(checkout) = checkout else {
                            return Ok(None);
                        };
                        targets.push(checkout);
                    }
                }
            }
            let ids: Vec<_> = if targets.is_empty() {
                pieces.iter().map(|(_, origin)| *origin).collect()
            } else {
                targets.clone()
            };
            let roots = db.checkout_roots(&ids)?;
            Ok(Some(
                roots
                    .into_iter()
                    .enumerate()
                    .map(|(i, root)| (targets.get(i).copied(), root))
                    .collect(),
            ))
        })
        .await?;
    found.ok_or_else(|| RuntimeError::IsolationRefused {
        thread: child.thread,
        reason: "the parent's current checkout no longer matches the subthread's source".to_owned(),
    })
}

fn active_root(
    db: &trama_db::Db,
    checkout: CheckoutId,
    copy: Option<&Isolation>,
) -> Result<PathBuf, trama_db::DbError> {
    match copy {
        Some(copy) => Ok(copy.root.clone()),
        None => Ok(db.checkout(checkout)?.root),
    }
}

pub(super) fn parent_root(
    db: &trama_db::Db,
    parent: ThreadId,
) -> Result<PathBuf, trama_db::DbError> {
    let parent_copy = db.isolation(parent)?.filter(Isolation::is_live);
    active_root(db, db.thread(parent)?.checkout_id, parent_copy.as_ref())
}

/// O merge de um worktree: confere que ele está limpo e roda o `git merge --no-ff`.
async fn git_piece(
    piece: &IsolatedPiece,
    origin: &std::path::Path,
    env: &[(std::ffi::OsString, std::ffi::OsString)],
) -> PieceOutcome {
    let Some(branch) = piece.branch.clone() else {
        return PieceOutcome::Failed {
            reason: "a peça não tem branch".to_owned(),
        };
    };
    let live = piece.checkout.is_some() && piece.root.is_dir();
    let (env, dir, origin) = (env.to_vec(), piece.root.clone(), origin.to_path_buf());
    let merged = branch.clone();
    tokio::task::spawn_blocking(move || {
        if live {
            match git::uncommitted(&env, &dir) {
                Ok(files) if !files.is_empty() => {
                    return PieceOutcome::Git {
                        branch: merged,
                        merge: GitMerge::Uncommitted { files },
                    };
                }
                Ok(_) => {}
                Err(reason) => return PieceOutcome::Failed { reason },
            }
        }
        let merge = match git::merge(&env, &origin, &merged) {
            Merging::Merged => GitMerge::Merged,
            Merging::UpToDate => GitMerge::UpToDate,
            Merging::Conflict { files } => GitMerge::Conflict { files },
            Merging::Failed { reason } => return PieceOutcome::Failed { reason },
        };
        PieceOutcome::Git {
            branch: merged,
            merge,
        }
    })
    .await
    .unwrap_or_else(|error| PieceOutcome::Failed {
        reason: error.to_string(),
    })
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
