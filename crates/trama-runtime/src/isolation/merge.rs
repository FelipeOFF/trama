//! O merge da cópia de volta na pasta original (K11 e K17), peça por peça: um `git merge --no-ff`
//! da branch da thread na branch atual da origem, ou o `merge_timeline` da linha do tempo, com os
//! arquivos que os dois lados mexeram e os avisos do merge.

use std::fmt::Write as _;
use std::path::PathBuf;

use trama_core::ThreadId;
use trama_db::{IsolatedPiece, IsolationKind, MergeWarning};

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
    let isolation = inner
        .db
        .run(move |db| db.isolation(thread))
        .await?
        .ok_or(RuntimeError::NotIsolated { thread })?;
    let env = git::environment(inner.home.as_deref());
    let origins = super::teardown::origins(inner, &isolation).await?;
    let mut pieces = Vec::new();
    // Numa cópia viva, as peças recolhidas de uma cópia de antes ficam de fora: o merge leva só a
    // cópia de agora. Numa cópia recolhida, as peças guardam o trabalho, e o merge as leva.
    let live = isolation.is_live();
    for (piece, origin) in isolation.pieces.into_iter().zip(origins) {
        if live && piece.removed_at.is_some() {
            continue;
        }
        let outcome = match piece.kind {
            IsolationKind::Git => git_piece(&piece, &origin, &env).await,
            IsolationKind::Timeline => {
                let label = piece.label.clone();
                match inner
                    .db
                    .run(move |db| db.merge_isolated(thread, &label))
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
    Ok(MergeReport { thread, pieces })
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
mod tests {
    use super::*;
    use trama_core::CheckoutId;
    use trama_db::PostponeReason;

    fn piece(label: &str, outcome: PieceOutcome) -> PieceMerge {
        PieceMerge {
            label: label.to_owned(),
            origin: PathBuf::from("/origem"),
            outcome,
        }
    }

    fn git(merge: GitMerge) -> PieceOutcome {
        PieceOutcome::Git {
            branch: "trama/x".to_owned(),
            merge,
        }
    }

    fn report() -> MergeReport {
        let checkout = CheckoutId::new();
        MergeReport {
            thread: ThreadId::new(),
            pieces: vec![
                piece("", git(GitMerge::Merged)),
                piece("api", git(GitMerge::UpToDate)),
                piece(
                    "web",
                    git(GitMerge::Uncommitted {
                        files: vec!["a.txt".to_owned()],
                    }),
                ),
                piece(
                    "lib",
                    git(GitMerge::Conflict {
                        files: vec![PathBuf::from("b.txt")],
                    }),
                ),
                piece(
                    "docs",
                    PieceOutcome::Timeline {
                        both: vec![PathBuf::from("c.md")],
                        warnings: vec![
                            MergeWarning::NotWritable {
                                checkout,
                                reason: "somente leitura".to_owned(),
                            },
                            MergeWarning::CheckoutUnavailable { checkout },
                            MergeWarning::Postponed {
                                checkout,
                                path: PathBuf::from("d.md"),
                                reason: PostponeReason::Changed,
                            },
                        ],
                    },
                ),
                piece(
                    "x",
                    PieceOutcome::Failed {
                        reason: "quebrou".to_owned(),
                    },
                ),
            ],
        }
    }

    #[test]
    fn the_person_reads_a_line_per_piece_and_per_warning() {
        let lines = report().lines();

        assert_eq!(lines.len(), 10, "{lines:#?}");
        assert_eq!(
            lines[0],
            "/origem: a branch trama/x entrou com git merge --no-ff"
        );
        assert_eq!(
            lines[1],
            "api (/origem): a branch trama/x não tinha nada novo"
        );
        assert!(
            lines[2].contains("mudanças não commitadas: a.txt"),
            "{}",
            lines[2]
        );
        assert!(
            lines[3].contains("parou em conflito em `b.txt`"),
            "{}",
            lines[3]
        );
        assert_eq!(lines[4], "docs (/origem): as edições da cópia entraram");
        assert!(
            lines[5].contains("os dois lados mexeram em `c.md`"),
            "{}",
            lines[5]
        );
        assert!(
            lines[6].contains("não aceita escrita (somente leitura)"),
            "{}",
            lines[6]
        );
        assert!(lines[7].contains("indisponível"), "{}", lines[7]);
        assert!(
            lines[8].starts_with("docs (/origem): d.md ficou como estava"),
            "{}",
            lines[8]
        );
        assert_eq!(lines[9], "x (/origem): o merge não rodou: quebrou");
    }

    #[test]
    fn the_agent_reads_each_piece_and_the_report_is_incomplete_with_a_conflict() {
        let report = report();
        let text = report.for_agent();

        assert!(report.incomplete());
        for expected in [
            "- `.` into /origem: merged branch `trama/x`",
            "- `api` into /origem: branch `trama/x` had nothing new",
            "Commit them on `trama/x`",
            "stopped on conflicts in `b.txt`",
            "Both sides changed `c.md`",
            "does not accept writes (somente leitura)",
            "A checkout of the merge is unavailable",
            "`d.md` was left as it was on disk",
            "- `x` into /origem: not merged: quebrou",
        ] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
        let clean = MergeReport {
            thread: ThreadId::new(),
            pieces: vec![piece("", git(GitMerge::Merged))],
        };
        assert!(!clean.incomplete());
    }
}
