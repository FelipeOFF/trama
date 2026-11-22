//! O cliente remoto não tem banco, LLM nem chaves (J09): usa o `trama-core` e as tools do
//! `trama-tools`, sem rede. A árvore de dependências sai do `Cargo.lock` do workspace.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// As dependências de cada pacote do `Cargo.lock`, pelo nome.
fn lock() -> HashMap<String, Vec<String>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    let text = std::fs::read_to_string(path).unwrap();
    let lock: toml::Table = text.parse().unwrap();
    lock["package"]
        .as_array()
        .unwrap()
        .iter()
        .map(|package| {
            let name = package["name"].as_str().unwrap().to_owned();
            let dependencies = package
                .get("dependencies")
                .and_then(toml::Value::as_array)
                .map(|list| {
                    list.iter()
                        // Uma dependência com duas versões no lock vem como `nome versão`.
                        .map(|entry| {
                            entry
                                .as_str()
                                .unwrap()
                                .split(' ')
                                .next()
                                .unwrap()
                                .to_owned()
                        })
                        .collect()
                })
                .unwrap_or_default();
            (name, dependencies)
        })
        .collect()
}

#[test]
fn the_client_depends_on_neither_the_runtime_nor_the_db_nor_the_llm_nor_the_network() {
    let lock = lock();
    let mut reached = BTreeSet::new();
    let mut pending = vec!["trama-remote".to_owned()];
    while let Some(name) = pending.pop() {
        for dependency in lock.get(&name).into_iter().flatten() {
            if reached.insert(dependency.clone()) {
                pending.push(dependency.clone());
            }
        }
    }

    for needed in [
        "trama-core",
        "trama-tools",
        "trama-fuzzy",
        "trama-remote-protocol",
    ] {
        assert!(reached.contains(needed), "{needed} fora de {reached:?}");
    }
    for forbidden in [
        "trama-runtime",
        "trama-db",
        "trama-llm",
        "trama-mcp",
        "trama-acp",
        "rusqlite",
        "reqwest",
        "hyper",
        "h2",
        "rustls",
        "rmcp",
        "tokio-tungstenite",
    ] {
        assert!(!reached.contains(forbidden), "{forbidden} em {reached:?}");
    }
}
