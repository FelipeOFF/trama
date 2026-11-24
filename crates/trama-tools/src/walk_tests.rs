//! A caminhada confinada conserva os filtros e a ordem da biblioteca que a precedeu.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;

use ignore::WalkBuilder;
use ignore::overrides::OverrideBuilder;

use super::Walk;
use crate::path::{Resolved, resolve};

fn previous_walk(target: &Resolved, globs: &[String]) -> Vec<PathBuf> {
    let mut overrides = OverrideBuilder::new(&target.root);
    for glob in globs {
        overrides.add(glob).unwrap();
    }
    let mut walk = WalkBuilder::new(&target.root);
    walk.standard_filters(false)
        .git_ignore(true)
        .require_git(false)
        .hidden(false)
        .parents(false)
        .follow_links(false)
        .sort_by_file_name(Ord::cmp)
        .overrides(overrides.build().unwrap());
    let inside = target.real.clone();
    walk.filter_entry(move |entry| {
        ![".git", ".jj"]
            .iter()
            .any(|name| entry.file_name() == *name)
            && (inside.starts_with(entry.path()) || entry.path().starts_with(&inside))
    });
    walk.build()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(ignore::DirEntry::into_path)
        .collect()
}

#[test]
fn confined_walk_matches_the_previous_filters_and_order_on_regular_files() {
    let dir = tempfile::tempdir().unwrap();
    for (file, contents) in [
        (".gitignore", "target/\n*.tmp\n/root.rs\n"),
        (".ignore", "*.rs\n"),
        ("root.rs", ""),
        (".hidden.rs", ""),
        ("target/generated.rs", ""),
        ("src/main.rs", ""),
        ("src/tmp.tmp", ""),
        ("src/.gitignore", "hidden.rs\n"),
        ("src/hidden.rs", ""),
        ("src/nested/.gitignore", "!hidden.rs\n"),
        ("src/nested/hidden.rs", ""),
        ("vendor/.git", "gitdir: elsewhere\n"),
        ("vendor/.gitignore", "\u{feff}hidden.rs\n"),
        ("vendor/hidden.rs", ""),
        ("vendor/kept.tmp", ""),
        (".jj/store", ""),
    ] {
        let file = dir.path().join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    }
    for path in [".", "src", "src/main.rs", "vendor"] {
        let target = resolve(dir.path(), path).unwrap();
        for globs in [vec![], vec!["*.rs".to_owned()], vec!["!*.rs".to_owned()]] {
            let mut found = Vec::new();
            Walk::new(&target, &globs).unwrap().files(|path| {
                found.push(path.to_path_buf());
                true
            });
            assert_eq!(found, previous_walk(&target, &globs), "{path} {globs:?}");
        }
    }
}

#[test]
fn the_hidden_folder_of_the_isolated_checkouts_is_walked_only_toward_a_target_inside_it() {
    let dir = tempfile::tempdir().unwrap();
    for file in ["src/main.rs", ".trama-wt/refatora/src/main.rs"] {
        let file = dir.path().join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
    let walked = |path: &str| {
        let target = resolve(dir.path(), path).unwrap();
        let mut found = Vec::new();
        Walk::new(&target, &[]).unwrap().files(|file| {
            found.push(file.strip_prefix(&target.root).unwrap().to_path_buf());
            true
        });
        found
    };

    assert_eq!(walked("."), [PathBuf::from("src/main.rs")]);
    assert_eq!(
        walked(".trama-wt/refatora"),
        [PathBuf::from(".trama-wt/refatora/src/main.rs")]
    );
}
