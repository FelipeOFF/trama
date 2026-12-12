// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::collections::BTreeMap;

use super::*;

#[test]
fn the_seen_key_names_the_base_the_person_chose_for_the_checkout() {
    let checkout = CheckoutId::new();
    let other = CheckoutId::new();
    let develop = DiffBase::default_branch().with_branch(checkout, "develop".to_owned());

    assert_eq!(DiffBase::default_branch().seen_key(checkout), "branch");
    assert_eq!(develop.seen_key(checkout), "branch:develop");
    assert_eq!(develop.seen_key(other), "branch");
    assert_eq!(DiffBase::LastCommit.seen_key(checkout), "last_commit");
    assert_eq!(DiffBase::LastTurn.seen_key(checkout), "last_turn");
}

#[test]
fn the_default_branch_and_the_same_branch_picked_by_name_are_different_bases() {
    let checkout = CheckoutId::new();
    let picked = DiffBase::default_branch().with_branch(checkout, "main".to_owned());

    assert_ne!(
        DiffBase::default_branch().seen_key(checkout),
        picked.seen_key(checkout)
    );
}

#[test]
fn a_base_reads_back_from_its_kind_and_branches() {
    let one = CheckoutId::new();
    let two = CheckoutId::new();
    let branches = DiffBase::default_branch()
        .with_branch(one, "develop".to_owned())
        .with_branch(two, "release".to_owned());
    let all = [
        DiffBase::default_branch(),
        branches,
        DiffBase::LastCommit,
        DiffBase::LastTurn,
    ];

    for base in all {
        let picked = match &base {
            DiffBase::Branch { branches } => branches.clone(),
            DiffBase::LastCommit | DiffBase::LastTurn => BTreeMap::new(),
        };
        let read = DiffBase::from_parts(base.kind_text(), picked).unwrap();
        assert_eq!(read, base);
    }
    assert_eq!(DiffBase::default_branch().kind_text(), "branch");
    assert_eq!(DiffBase::LastCommit.kind_text(), "last_commit");
    assert_eq!(DiffBase::LastTurn.kind_text(), "last_turn");
}

#[test]
fn an_unknown_kind_is_an_error() {
    let error = DiffBase::from_parts("uncommitted", BTreeMap::new()).unwrap_err();

    assert_eq!(error.kind, "DiffBase");
    assert_eq!(error.value, "uncommitted");
}

#[test]
fn branches_kept_for_another_kind_are_dropped() {
    let checkout = CheckoutId::new();
    let branches = BTreeMap::from([(checkout, "develop".to_owned())]);

    assert_eq!(
        DiffBase::from_parts("last_turn", branches).unwrap(),
        DiffBase::LastTurn
    );
}
