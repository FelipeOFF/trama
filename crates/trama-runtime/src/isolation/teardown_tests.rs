//! O que falta mesclar de uma cópia, peça por peça, e como a pessoa o lê.

use super::{Ahead, Left, PieceLeft, Unmerged};
use crate::isolation::PieceLabel;

#[test]
fn each_kind_of_pending_work_becomes_a_line_with_the_place_of_the_piece() {
    let unmerged = Unmerged {
        pieces: vec![
            PieceLeft {
                place: PieceLabel::of(""),
                left: Left {
                    uncommitted: 2,
                    ahead: Some(Ahead {
                        commits: 3,
                        branch: "trama/oi".to_owned(),
                        into: "main".to_owned(),
                    }),
                    timeline: false,
                },
            },
            PieceLeft {
                place: PieceLabel::of("api"),
                left: Left {
                    timeline: true,
                    ..Left::default()
                },
            },
        ],
    };

    assert_eq!(
        unmerged.lines(),
        [
            ".: 2 arquivo(s) com mudança não commitada no worktree",
            ".: 3 commit(s) na branch trama/oi que main não tem",
            "api: edições da cópia que a pasta original ainda não tem",
        ]
    );
    assert!(unmerged.has("api") && unmerged.has("") && !unmerged.has("web"));
    assert!(!unmerged.is_empty() && Unmerged::default().is_empty());
    assert!(Left::default().is_empty());
}
