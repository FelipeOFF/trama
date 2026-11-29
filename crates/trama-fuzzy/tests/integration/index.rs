//! O índice dos caminhos de um checkout (J30, J32): os arquivos que o `.gitignore` não ignora e a
//! busca de um `@x` por caminho exato ou por final de caminho.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use trama_fuzzy::{Lookup, PathIndex};

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

#[test]
fn the_index_holds_the_files_the_gitignore_does_not_ignore() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, ".gitignore", "target/\n*.log\n");
    write(root, "src/main.rs", "");
    write(root, "src/gerado/.gitignore", "saida.txt\n");
    write(root, "src/gerado/saida.txt", "");
    write(root, "src/gerado/fonte.txt", "");
    write(root, "target/debug/app", "");
    write(root, "erro.log", "");
    write(root, ".github/workflows/ci.yml", "");
    write(root, ".git/config", "");
    fs::create_dir(root.join("empty")).unwrap();

    let index = PathIndex::build(root).unwrap();

    assert_eq!(
        index.paths(),
        [
            ".github/workflows/ci.yml",
            ".gitignore",
            "src/gerado/.gitignore",
            "src/gerado/fonte.txt",
            "src/main.rs",
        ]
    );
    assert_eq!(index.root(), root);
    assert!(index.is_directory("empty"));
    assert!(!index.is_directory("target"));
    assert_eq!(index.search_entries("empty", 1)[0].path, "empty/");
}

#[test]
fn the_gitignore_holds_outside_a_git_repository_too() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ".gitignore", "segredo.txt\n");
    write(dir.path(), "segredo.txt", "");
    write(dir.path(), "a.txt", "");

    let index = PathIndex::build(dir.path()).unwrap();

    assert_eq!(index.paths(), [".gitignore", "a.txt"]);
}

fn index() -> PathIndex {
    PathIndex::from_paths(
        "/projeto",
        [
            "src/main.rs",
            "crates/a/src/main.rs",
            "crates/b/src/main.rs",
            "crates/c/src/main.rs",
            "crates/d/src/main.rs",
            "crates/e/src/main.rs",
            "crates/f/src/main.rs",
            "docs/guia.md",
            "README.md",
        ],
    )
}

#[test]
fn an_exact_path_wins_over_the_paths_that_end_with_it() {
    assert_eq!(
        index().lookup("src/main.rs"),
        Lookup::Found("src/main.rs".to_owned())
    );
    assert_eq!(
        index().lookup("./docs/guia.md"),
        Lookup::Found("docs/guia.md".to_owned())
    );
}

#[test]
fn the_end_of_a_single_path_finds_it() {
    assert_eq!(
        index().lookup("guia.md"),
        Lookup::Found("docs/guia.md".to_owned())
    );
    assert_eq!(
        index().lookup("a/src/main.rs"),
        Lookup::Found("crates/a/src/main.rs".to_owned())
    );
}

#[test]
fn the_end_of_several_paths_gives_the_five_best_in_fuzzy_order() {
    let Lookup::Ambiguous(candidates) = index().lookup("main.rs") else {
        panic!("o `main.rs` deveria ser ambíguo");
    };
    assert_eq!(
        candidates,
        [
            "src/main.rs",
            "crates/a/src/main.rs",
            "crates/b/src/main.rs",
            "crates/c/src/main.rs",
            "crates/d/src/main.rs",
        ]
    );
}

#[test]
fn a_path_that_is_only_similar_is_not_found() {
    // `ain.rs` não é o fim de um componente, e `gia` só é parecido com `guia.md`.
    assert_eq!(index().lookup("ain.rs"), Lookup::Missing);
    assert_eq!(index().lookup("gia"), Lookup::Missing);
    assert_eq!(index().lookup(""), Lookup::Missing);
    assert!(!index().search("gia", 5).is_empty());
}

#[test]
fn the_search_ranks_the_whole_index_up_to_the_limit() {
    let found = index().search("guia", 3);
    assert_eq!(found[0].path, "docs/guia.md");
    assert!(found.len() <= 3, "{found:?}");
    assert_eq!(index().search("main", 2).len(), 2);
}

#[test]
fn the_directories_of_the_files_are_searched_with_them_ending_with_a_slash() {
    let index = index();
    assert!(index.is_directory("crates/a/src"));
    assert!(index.is_directory("docs"));
    assert!(!index.is_directory("doc"));
    assert!(!index.is_directory("docs/guia.md"));

    let found: Vec<String> = index
        .search_entries("docs", 3)
        .into_iter()
        .map(|found| found.path)
        .collect();
    assert_eq!(found, ["docs/", "docs/guia.md"]);
    let all = index.search_entries("", 100);
    assert_eq!(all.len(), 9 + 15, "{all:?}");
    assert_eq!(all[0].path, "src/");
}
