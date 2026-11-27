//! As tools de arquivo do lado remoto dão a saída e os erros das tools locais no mesmo checkout,
//! e não saem da raiz do checkout remoto.

use std::path::Path;

use serde_json::{Value, json};
use trama_core::Redactions;
use trama_tools::{CancellationToken, Context, Output};

use crate::common::{Fixture, Remote, write};

/// O mesmo checkout de exemplo, no remoto e numa pasta para as tools locais.
fn checkout(root: &Path) {
    write(
        root,
        "src/main.rs",
        "fn main() {\n    println!(\"oi\");\n}\n",
    );
    write(
        root,
        "src/lib.rs",
        "pub fn soma(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    );
    write(root, "notas.txt", "um\ndois\ntrês\n");
    write(root, "docs/guia.md", "# Guia\n\nTexto.\n");
}

fn local(root: &Path, run: fn(Value, &Context) -> Output, input: Value) -> Output {
    let context = Context {
        workspace_root: root.to_path_buf(),
        root: root.to_path_buf(),
        members: Vec::new(),
        attached: Vec::new(),
        start: None,
        redactions: Redactions::new(),
        cancel: CancellationToken::new(),
    };
    run(input, &context)
}

/// Roda a tool no remoto e localmente e confere que as duas deram o mesmo.
async fn same(
    remote: &mut Remote,
    local_root: &Path,
    method: &str,
    run: fn(Value, &Context) -> Output,
    input: Value,
) -> Value {
    let result = remote.tool(method, input.clone()).await;
    let expected = local(local_root, run, input.clone());
    assert_eq!(
        result["content"], expected.content,
        "{method} {input}: {result}"
    );
    assert_eq!(result["is_error"], expected.is_error, "{method} {input}");
    result
}

struct Both {
    fixture: Fixture,
    local: tempfile::TempDir,
    remote: Remote,
}

async fn both() -> Both {
    let fixture = Fixture::new();
    checkout(&fixture.checkout());
    let local = tempfile::tempdir().unwrap();
    checkout(local.path());
    let remote = fixture.initialized(fixture.params()).await;
    Both {
        fixture,
        local,
        remote,
    }
}

#[tokio::test]
async fn reading_listing_and_searching_give_what_the_local_tools_give() {
    let mut both = both().await;
    let local = both.local.path().to_path_buf();
    let remote = &mut both.remote;
    let read = trama_tools::read_file::run;
    let list = trama_tools::list_directory::run;
    let grep = trama_tools::grep::run;

    let shown = same(
        remote,
        &local,
        "files/read",
        read,
        json!({"path": "src/main.rs"}),
    )
    .await;
    same(
        remote,
        &local,
        "files/read",
        read,
        json!({"path": "notas.txt", "start_line": 2, "end_line": 3}),
    )
    .await;
    same(
        remote,
        &local,
        "files/read",
        read,
        json!({"path": "falta.txt"}),
    )
    .await;
    same(remote, &local, "files/read", read, json!({"caminho": "x"})).await;
    same(remote, &local, "files/list", list, json!({})).await;
    same(remote, &local, "files/list", list, json!({"path": "src"})).await;
    same(
        remote,
        &local,
        "files/grep",
        grep,
        json!({"pattern": "fn \\w+"}),
    )
    .await;
    same(
        remote,
        &local,
        "files/grep",
        grep,
        json!({"pattern": "(", "literal": false}),
    )
    .await;

    assert!(
        shown["content"].as_str().unwrap().contains("println!"),
        "{shown}"
    );
    assert_eq!(
        shown["touched"],
        json!([both
            .fixture
            .checkout()
            .canonicalize()
            .unwrap()
            .join("src/main.rs")])
    );
}

#[tokio::test]
async fn editing_and_patching_give_what_the_local_tools_give() {
    let mut both = both().await;
    let local = both.local.path().to_path_buf();
    let remote = &mut both.remote;
    let edit = trama_tools::edit_file::run;
    let patch = trama_tools::apply_patch::run;

    same(
        remote,
        &local,
        "files/edit",
        edit,
        json!({"path": "notas.txt", "edits": [{"old_string": "dois", "new_string": "2"}]}),
    )
    .await;
    same(
        remote,
        &local,
        "files/edit",
        edit,
        json!({"path": "notas.txt", "edits": [{"old_string": "quatro", "new_string": "4"}]}),
    )
    .await;
    let text = "*** Begin Patch\n*** Add File: novo.txt\n+novo\n*** Update File: src/lib.rs\n@@\n \
                pub fn soma(a: i32, b: i32) -> i32 {\n-    a + b\n+    b + a\n }\n*** Delete File: \
                docs/guia.md\n*** End Patch";
    same(remote, &local, "files/patch", patch, json!(text)).await;
    same(remote, &local, "files/patch", patch, json!({"patch": text})).await;
    same(remote, &local, "files/patch", patch, json!(text)).await;

    let fixture = &both.fixture;
    for path in ["notas.txt", "novo.txt", "src/lib.rs"] {
        assert_eq!(
            fixture.read(path),
            std::fs::read_to_string(local.join(path)).unwrap(),
            "{path}"
        );
    }
    assert!(!fixture.checkout().join("docs/guia.md").exists());
}

#[tokio::test]
async fn a_path_outside_the_checkout_is_refused_like_the_local_tools_without_touching_it() {
    let mut both = both().await;
    let local = both.local.path().to_path_buf();
    let outside = both.fixture.dir().join("fora.txt");
    std::fs::write(&outside, "de fora\n").unwrap();
    std::os::unix::fs::symlink(&outside, both.fixture.checkout().join("atalho.txt")).unwrap();
    std::os::unix::fs::symlink(&outside, local.join("atalho.txt")).unwrap();
    let absolute = outside.display().to_string();
    let remote = &mut both.remote;
    let read = trama_tools::read_file::run;
    let edit = trama_tools::edit_file::run;
    let patch = trama_tools::apply_patch::run;

    for path in ["../fora.txt", absolute.as_str(), "atalho.txt"] {
        let result = same(remote, &local, "files/read", read, json!({"path": path})).await;
        assert_eq!(result["is_error"], true, "{path}: {result}");
        assert!(
            !result["content"].as_str().unwrap().contains("de fora"),
            "{result}"
        );
        let edit_input =
            json!({"path": path, "edits": [{"old_string": "de fora", "new_string": "x"}]});
        let result = same(remote, &local, "files/edit", edit, edit_input).await;
        assert_eq!(result["is_error"], true, "{path}: {result}");
    }
    let escape = "*** Begin Patch\n*** Add File: ../novo-fora.txt\n+x\n*** End Patch";
    let result = same(remote, &local, "files/patch", patch, json!(escape)).await;
    let listing = same(
        remote,
        &local,
        "files/list",
        trama_tools::list_directory::run,
        json!({"path": ".."}),
    )
    .await;

    assert_eq!(result["is_error"], true, "{result}");
    assert_eq!(listing["is_error"], true, "{listing}");
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "de fora\n");
    assert!(!both.fixture.dir().join("novo-fora.txt").exists());
}
