//! O pacote de mudanças recebido em memória: um pacote vindo de outra instância só entra inteiro,
//! depois de conferido.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::collections::HashSet;
use std::path::PathBuf;

use trama_core::{FileId, TimelineId, Timestamp, TreeId};
use trama_sync::{
    Blob, Change, CommitInfo, Content, ContentHash, Edit, Heads, Pack, PackError, Tree, UnsafePath,
};

const INFO: CommitInfo<'static> = CommitInfo {
    message: "teste",
    time: Timestamp::from_millis(0),
};

/// Os caminhos locais de um checkout, que nunca entram na árvore: o marcador e o temporário dele.
fn excluded() -> Vec<PathBuf> {
    vec![
        PathBuf::from(".trama/checkout.local.json"),
        PathBuf::from(".trama/checkout.local.json.tmp"),
    ]
}

fn create(path: &str, content: Content) -> Edit {
    Edit::Create {
        id: FileId::new(),
        path: path.to_owned(),
        executable: false,
        content,
    }
}

fn text(body: &str) -> Content {
    Content::Text(body.to_owned())
}

/// Um pacote com a árvore inteira de outra instância, depois de cada lote de edições, em ordem.
fn pack(batches: &[Vec<Edit>], blobs: Vec<Blob>) -> Pack {
    let (mut origin, created) = Tree::create([1; 16], INFO).unwrap();
    let mut heads = created.heads.clone();
    let mut changes = vec![created.change];
    for edits in batches {
        let commit = origin.apply(&heads, edits, INFO).unwrap().unwrap();
        heads = commit.heads;
        changes.push(commit.change);
    }
    Pack {
        tree: TreeId::new(),
        epoch: 0,
        timeline: TimelineId::new(),
        heads,
        changes,
        blobs,
    }
}

/// Uma árvore vazia de outra instância.
fn receiver() -> Tree {
    Tree::load::<Vec<u8>>(&[], [2; 16]).unwrap()
}

fn receive(tree: &mut Tree, pack: &Pack) -> Result<(), PackError> {
    tree.receive(pack, &excluded(), &HashSet::new())
}

#[test]
fn a_package_with_a_path_that_leaves_the_checkout_or_touches_git_or_the_marker_is_refused() {
    let cases = [
        ("../fora.txt", UnsafePath::Parent),
        ("src/../../fora.txt", UnsafePath::Parent),
        ("/tmp/fora.txt", UnsafePath::Absolute),
        (".git/config", UnsafePath::Git),
        ("src/.GIT/hooks/pre-commit", UnsafePath::Git),
        (".trama/checkout.local.json", UnsafePath::Marker),
        (".Trama/Checkout.Local.JSON", UnsafePath::Marker),
        (".trama/checkout.local.json.tmp", UnsafePath::Marker),
        ("src//lib.rs", UnsafePath::Malformed),
        ("./lib.rs", UnsafePath::Malformed),
        ("", UnsafePath::Malformed),
    ];
    for (path, problem) in cases {
        let pack = pack(&[vec![create(path, text("x\n"))]], vec![]);
        let mut tree = receiver();
        let before = tree.heads();

        let error = receive(&mut tree, &pack).unwrap_err();

        assert_eq!(
            error,
            PackError::Path {
                path: path.to_owned(),
                problem
            },
            "{path:?}"
        );
        assert_eq!(tree.heads(), before, "{path:?}");
    }
}

#[test]
fn a_package_is_refused_by_any_path_its_changes_bring_even_one_renamed_away_later() {
    let id = FileId::new();
    let pack = pack(
        &[
            vec![Edit::Create {
                id,
                path: "../fora.txt".to_owned(),
                executable: false,
                content: text("x\n"),
            }],
            vec![Edit::Rename {
                id,
                path: "dentro.txt".to_owned(),
            }],
        ],
        vec![],
    );

    assert_eq!(
        receive(&mut receiver(), &pack).unwrap_err(),
        PackError::Path {
            path: "../fora.txt".to_owned(),
            problem: UnsafePath::Parent,
        }
    );
}

#[test]
fn paths_inside_the_checkout_with_dots_in_names_are_accepted() {
    let pack = pack(
        &[vec![
            create(".trama/.gitignore", text("checkout.local.json\n")),
            create("..notas/a..b.txt", text("x\n")),
            create(".github/workflows/ci.yml", text("on: push\n")),
        ]],
        vec![],
    );
    let mut tree = receiver();

    receive(&mut tree, &pack).unwrap();

    let paths: Vec<String> = tree
        .files(&pack.heads)
        .unwrap()
        .into_iter()
        .map(|file| file.path)
        .collect();
    assert_eq!(
        paths,
        [
            "..notas/a..b.txt",
            ".github/workflows/ci.yml",
            ".trama/.gitignore"
        ]
    );
}

#[test]
fn a_package_with_a_blob_whose_content_does_not_match_its_hash_is_refused() {
    let hash = ContentHash::of(&[0xff, 0x00]);
    let pack = pack(
        &[vec![create("imagem.bin", Content::Binary(hash))]],
        vec![Blob {
            hash,
            bytes: vec![0xff, 0x01],
        }],
    );
    let mut tree = receiver();
    let before = tree.heads();

    assert_eq!(
        receive(&mut tree, &pack).unwrap_err(),
        PackError::BlobHash { hash }
    );
    assert_eq!(tree.heads(), before);
}

#[test]
fn a_package_without_a_blob_its_changes_cite_is_refused_unless_the_tree_already_stores_it() {
    let hash = ContentHash::of(&[0xff, 0x00]);
    let pack = pack(&[vec![create("imagem.bin", Content::Binary(hash))]], vec![]);

    assert_eq!(
        receive(&mut receiver(), &pack).unwrap_err(),
        PackError::MissingBlob { hash }
    );
    receiver()
        .receive(&pack, &excluded(), &HashSet::from([hash]))
        .unwrap();
}

#[test]
fn bytes_that_are_not_a_package_are_refused() {
    let bytes = pack(&[vec![create("a.txt", text("x\n"))]], vec![])
        .to_bytes()
        .unwrap();

    for broken in [
        &b"nada"[..],
        &bytes[..bytes.len() - 1],
        &[&bytes[..], b"!"].concat(),
    ] {
        assert!(matches!(
            Pack::from_bytes(broken),
            Err(PackError::Format(_))
        ));
    }
    assert_eq!(
        Pack::from_bytes(&bytes).unwrap().to_bytes().unwrap(),
        bytes,
        "o pacote lido volta aos mesmos bytes"
    );
}

#[test]
fn a_package_whose_changes_do_not_form_a_tree_document_is_refused() {
    // Uma mudança de outro documento Automerge, sem o mapa de arquivos.
    let mut other = automerge::Automerge::new();
    let mut tx = other.transaction();
    automerge::transaction::Transactable::put(&mut tx, automerge::ROOT, "files", "não é um mapa")
        .unwrap();
    tx.commit();
    let change = Change::from_bytes(other.get_changes(&[])[0].raw_bytes()).unwrap();
    let mut pack = pack(&[], vec![]);
    pack.heads = Heads::from_bytes(change.hash()).unwrap();
    pack.changes = vec![change];
    let mut tree = receiver();
    let before = tree.heads();

    let error = receive(&mut tree, &pack).unwrap_err();

    assert!(matches!(error, PackError::Document(_)), "{error:?}");
    assert_eq!(tree.heads(), before);
}
