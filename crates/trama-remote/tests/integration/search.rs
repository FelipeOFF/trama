//! O `files/search`: a busca fuzzy do checkout remoto com o motor da Referência `@`, sem os
//! arquivos que o `.gitignore` ignora.

use serde_json::json;

use crate::common::Fixture;

#[tokio::test]
async fn the_search_ranks_the_files_the_gitignore_does_not_ignore() {
    let fixture = Fixture::new();
    fixture.write(".gitignore", "target/\n*.log\n");
    fixture.write("src/main.rs", "");
    fixture.write("src/remote/main_loop.rs", "");
    fixture.write("docs/manual.md", "");
    fixture.write("target/main.rs", "");
    fixture.write("main.log", "");
    let mut remote = fixture.initialized(fixture.params()).await;

    let result = remote
        .call("files/search", json!({"query": "main", "limit": 2}))
        .await;

    let paths: Vec<&str> = result["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|found| found["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        paths,
        ["src/main.rs", "src/remote/main_loop.rs"],
        "{result}"
    );
    assert!(
        result["matches"][0]["score"].as_i64().unwrap() > 0,
        "{result}"
    );
    assert_eq!(result["lookup"], json!({"kind": "missing"}));
}

#[tokio::test]
async fn the_search_resolves_the_query_as_a_reference() {
    let fixture = Fixture::new();
    fixture.write("src/main.rs", "");
    fixture.write("tools/main.rs", "");
    fixture.write("docs/manual.md", "");
    let mut remote = fixture.initialized(fixture.params()).await;

    let found = remote
        .call("files/search", json!({"query": "manual.md"}))
        .await;
    let ambiguous = remote
        .call("files/search", json!({"query": "main.rs"}))
        .await;

    assert_eq!(
        found["lookup"],
        json!({"kind": "found", "path": "docs/manual.md"})
    );
    assert_eq!(
        ambiguous["lookup"],
        json!({"kind": "ambiguous", "paths": ["src/main.rs", "tools/main.rs"]})
    );
    assert_eq!(ambiguous["matches"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_new_file_shows_in_the_next_search() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "");
    let mut remote = fixture.initialized(fixture.params()).await;
    remote.call("files/search", json!({"query": "novo"})).await;

    fixture.write("novo.txt", "");
    let result = remote.call("files/search", json!({"query": "novo"})).await;

    assert_eq!(result["matches"][0]["path"], "novo.txt", "{result}");
}

#[tokio::test]
async fn a_checkout_that_does_not_exist_is_an_error() {
    let fixture = Fixture::new();
    let mut params = fixture.params();
    params["root"] = json!(fixture.dir().join("falta"));
    let mut remote = fixture.initialized(params).await;

    let reply = remote.request("files/search", json!({"query": "x"})).await;

    assert_eq!(reply["error"]["code"], -32603, "{reply}");
}
