//! O resultado do merge para o agente.

#![allow(clippy::unwrap_used, clippy::expect_used)]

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
