//! O `git/status`: o remote, o HEAD e a branch de cada repositório pedido, sem fetch, e só se a
//! pasta existe num checkout sem git.

use std::path::Path;
use std::process::Command;

use serde_json::json;

use crate::common::Fixture;

/// Roda o git na pasta, sem as configurações de quem roda os testes.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Teste")
        .env("GIT_AUTHOR_EMAIL", "teste@example.com")
        .env("GIT_COMMITTER_NAME", "Teste")
        .env("GIT_COMMITTER_EMAIL", "teste@example.com")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Um repositório com um commit na branch e o remote dados.
fn repository(dir: &Path, branch: &str, remote: Option<(&str, &str)>) -> String {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", branch]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(dir, &["add", "a.txt"]);
    git(dir, &["commit", "-q", "-m", "primeiro"]);
    if let Some((name, url)) = remote {
        git(dir, &["remote", "add", name, url]);
    }
    git(dir, &["rev-parse", "HEAD"])
}

#[tokio::test]
async fn each_repository_says_its_remote_head_and_branch() {
    let fixture = Fixture::new();
    let root = fixture.checkout();
    let root_head = repository(
        &root,
        "main",
        Some(("origin", "https://example.com/app.git")),
    );
    let lib_head = repository(
        &root.join("libs/core"),
        "feat/x",
        Some(("upstream", "git@example.com:core.git")),
    );
    let mut remote = fixture.initialized(fixture.params()).await;

    let result = remote
        .call(
            "git/status",
            json!({"repositories": ["", "libs/core", "libs/falta"]}),
        )
        .await;

    assert_eq!(
        result,
        json!({"repositories": [
            {"path": "", "exists": true, "git": {
                "remote_url": "https://example.com/app.git", "head": root_head, "branch": "main"}},
            {"path": "libs/core", "exists": true, "git": {
                "remote_url": "git@example.com:core.git", "head": lib_head, "branch": "feat/x"}},
            {"path": "libs/falta", "exists": false, "git": null},
        ]})
    );
}

#[tokio::test]
async fn a_detached_head_without_remote_and_an_empty_repository_say_what_they_lack() {
    let fixture = Fixture::new();
    let root = fixture.checkout();
    let head = repository(&root.join("solto"), "main", None);
    git(&root.join("solto"), &["checkout", "-q", "--detach"]);
    std::fs::create_dir_all(root.join("vazio")).unwrap();
    git(&root.join("vazio"), &["init", "-q", "-b", "main"]);
    let mut remote = fixture.initialized(fixture.params()).await;

    let result = remote
        .call("git/status", json!({"repositories": ["solto", "vazio"]}))
        .await;

    assert_eq!(
        result["repositories"][0]["git"],
        json!({"remote_url": null, "head": head, "branch": null})
    );
    assert_eq!(
        result["repositories"][1]["git"],
        json!({"remote_url": null, "head": null, "branch": "main"})
    );
}

#[tokio::test]
async fn a_checkout_without_git_says_only_whether_the_folder_exists() {
    let fixture = Fixture::new();
    fixture.write("pasta/a.txt", "a\n");
    fixture.write("arquivo.txt", "a\n");
    let mut remote = fixture.initialized(fixture.params()).await;

    let result = remote
        .call(
            "git/status",
            json!({"repositories": ["", "pasta", "arquivo.txt", "falta"]}),
        )
        .await;

    assert_eq!(
        result,
        json!({"repositories": [
            {"path": "", "exists": true, "git": null},
            {"path": "pasta", "exists": true, "git": null},
            {"path": "arquivo.txt", "exists": false, "git": null},
            {"path": "falta", "exists": false, "git": null},
        ]})
    );
}

#[tokio::test]
async fn the_status_does_not_fetch_and_does_not_leave_the_checkout() {
    let fixture = Fixture::new();
    let root = fixture.checkout();
    // Um remote que não existe: um fetch falharia, e o status não o tenta.
    repository(
        &root,
        "main",
        Some(("origin", "/caminho/que/nao/existe.git")),
    );
    std::os::unix::fs::symlink(fixture.dir(), root.join("atalho")).unwrap();
    let mut remote = fixture.initialized(fixture.params()).await;

    let fine = remote
        .call("git/status", json!({"repositories": [""]}))
        .await;
    let parent = remote
        .request("git/status", json!({"repositories": ["../"]}))
        .await;
    let absolute = remote
        .request("git/status", json!({"repositories": ["/tmp"]}))
        .await;
    let link = remote
        .request("git/status", json!({"repositories": ["atalho"]}))
        .await;

    assert_eq!(
        fine["repositories"][0]["git"]["remote_url"],
        "/caminho/que/nao/existe.git"
    );
    assert!(!root.join(".git/FETCH_HEAD").exists(), "o status fez fetch");
    for reply in [parent, absolute, link] {
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("checkout"),
            "{reply}"
        );
    }
}
