//! A ordem da busca fuzzy (J30): o peso das fronteiras de palavra dos caminhos, sem a prioridade
//! dos recentes, e o desempate pelo caminho mais curto.

// Asserções devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use trama_fuzzy::{rank, score};

/// A consulta, os caminhos e o que sai na frente.
const TABLE: [(&str, &[&str], &str); 7] = [
    // A fronteira de `_` vence o arquivo mais curto que só tem as letras.
    ("fb", &["fabric.rs", "foo_bar.rs"], "foo_bar.rs"),
    // As letras no começo de dois componentes vencem as do meio de uma palavra.
    (
        "ut",
        &["src/output.rs", "src/util/tests.rs"],
        "src/util/tests.rs",
    ),
    // A maiúscula do camelCase é uma fronteira.
    (
        "gc",
        &["src/logic.ts", "lib/getConfig.ts"],
        "lib/getConfig.ts",
    ),
    // No empate, o caminho mais curto.
    (
        "main",
        &["crates/a/src/main.rs", "src/main.rs"],
        "src/main.rs",
    ),
    // O `-` também separa palavras.
    (
        "tr",
        &["src/street.rs", "crates/trama-runtime.rs"],
        "crates/trama-runtime.rs",
    ),
    // As letras seguidas valem mais que as espalhadas.
    (
        "read",
        &["src/rename_all_docs.rs", "src/reader.rs"],
        "src/reader.rs",
    ),
    // Maiúsculas e minúsculas não importam.
    (
        "README",
        &["docs/readme.md", "src/ready.rs"],
        "docs/readme.md",
    ),
];

#[test]
fn the_expected_path_comes_first_for_each_query() {
    for (query, paths, expected) in TABLE {
        let ranked = rank(query, paths.iter().copied());
        assert_eq!(
            ranked.first().map(|found| found.path.as_str()),
            Some(expected),
            "consulta `{query}`: {ranked:?}"
        );
    }
}

#[test]
fn a_path_without_the_letters_in_order_does_not_match() {
    assert_eq!(score("zz", "src/main.rs"), None);
    assert_eq!(score("nm", "main"), None);
    assert!(score("mn", "main").is_some());
    let ranked = rank("lib", ["src/lib.rs", "Cargo.toml", "lib/a.rs"]);
    let paths: Vec<&str> = ranked.iter().map(|found| found.path.as_str()).collect();
    assert_eq!(paths, ["lib/a.rs", "src/lib.rs"]);
}

#[test]
fn an_empty_query_keeps_every_path_shortest_first() {
    let ranked = rank("", ["b/c.rs", "a.rs", "b.rs"]);
    let paths: Vec<&str> = ranked.iter().map(|found| found.path.as_str()).collect();
    assert_eq!(paths, ["a.rs", "b.rs", "b/c.rs"]);
}
