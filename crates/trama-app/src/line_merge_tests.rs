use super::{Merged, merge};

#[test]
fn adjacent_changes_only_conflict_on_the_shared_line() {
    assert_eq!(
        merge("a\nb\nc", "a\nB mine\nC mine", "A disk\nB disk\nc"),
        Merged {
            text: "A disk\nB disk\nC mine".into(),
            restored: Some("A disk\nB mine\nC mine".into()),
        }
    );
}

#[test]
fn edits_on_different_lines_are_joined() {
    let base = "one\ntwo\nthree\nfour\n";
    let mine = "ONE\ntwo\nthree\nfour\n";
    let disk = "one\ntwo\nthree\nFOUR\n";

    assert_eq!(
        merge(base, mine, disk),
        Merged {
            text: "ONE\ntwo\nthree\nFOUR\n".to_owned(),
            restored: None,
        }
    );
}

#[test]
fn where_both_sides_change_the_same_lines_the_disk_stays_and_mine_is_kept_apart() {
    let base = "one\ntwo\nthree\nfour\nfive\n";
    let mine = "ONE\ntwo\nthree (mine)\nfour\nfive\n";
    let disk = "one\ntwo\nthree (disk)\nfour\nFIVE\n";

    assert_eq!(
        merge(base, mine, disk),
        Merged {
            text: "ONE\ntwo\nthree (disk)\nfour\nFIVE\n".to_owned(),
            restored: Some("ONE\ntwo\nthree (mine)\nfour\nFIVE\n".to_owned()),
        }
    );
}

#[test]
fn the_same_change_on_both_sides_is_not_an_overlap() {
    let base = "a\nb\nc\n";
    let both = "a\nB\nc\n";

    assert_eq!(
        merge(base, both, both),
        Merged {
            text: both.to_owned(),
            restored: None,
        }
    );
}

#[test]
fn lines_added_at_the_same_place_overlap_and_lines_added_beside_a_change_do_not() {
    let base = "a\nb\n";
    assert_eq!(
        merge(base, "a\nmine\nb\n", "a\ndisk\nb\n"),
        Merged {
            text: "a\ndisk\nb\n".to_owned(),
            restored: Some("a\nmine\nb\n".to_owned()),
        }
    );
    assert_eq!(
        merge(base, "a\nadded\nb\n", "a\nB\n"),
        Merged {
            text: "a\nadded\nB\n".to_owned(),
            restored: None,
        }
    );
}

#[test]
fn a_side_without_changes_takes_the_other() {
    let base = "a\nb";
    assert_eq!(merge(base, base, "a\nb\nc").text, "a\nb\nc");
    assert_eq!(merge(base, "x\nb", base).text, "x\nb");
    assert_eq!(merge("", "mine\n", "").text, "mine\n");
}
