//! O nome da pasta e da branch da cópia quando outra thread já usa o mesmo.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{new_branch, unique};

#[test]
fn a_folder_that_exists_gets_the_first_free_numeric_suffix_and_is_reserved() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("fora/copia");
    assert_eq!(unique(base.clone()), Some(base.clone()));
    assert!(base.is_dir(), "a pasta escolhida já fica criada");
    std::fs::create_dir(dir.path().join("fora/copia-2")).unwrap();
    assert_eq!(unique(base), Some(dir.path().join("fora/copia-3")));
}

#[test]
fn a_branch_the_git_refuses_for_the_name_takes_the_next_and_another_refusal_stops() {
    let mut tried = Vec::new();
    let made = new_branch("trama/oi", |branch| {
        tried.push(branch.to_owned());
        if branch == "trama/oi-3" {
            Ok(())
        } else {
            Err(("already exists".to_owned(), true))
        }
    });
    assert_eq!(made.as_deref(), Ok("trama/oi-3"));
    assert_eq!(tried, ["trama/oi", "trama/oi-2", "trama/oi-3"]);

    let refused = new_branch("trama/oi", |_| Err(("invalid ref".to_owned(), false)));
    assert_eq!(refused, Err("invalid ref".to_owned()));
}
