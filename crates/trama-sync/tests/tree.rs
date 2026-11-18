//! A árvore em memória: exclusão gravada como valor, para a edição concorrente vencer na leitura.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use trama_core::{FileId, Timestamp};
use trama_sync::{CommitInfo, Content, Edit, File, Heads, Tree};

const INFO: CommitInfo<'static> = CommitInfo {
    message: "teste",
    time: Timestamp::from_millis(0),
};

fn heads(tree: &mut Tree, at: &Heads, edits: &[Edit]) -> Heads {
    tree.apply(at, edits, INFO).unwrap().unwrap().heads
}

fn text(body: &str) -> Content {
    Content::Text(body.to_owned())
}

/// Uma árvore com `a.txt` e os heads depois da criação.
fn tree_with_a_file() -> (Tree, FileId, Heads) {
    let (mut tree, created) = Tree::create([1; 16], INFO).unwrap();
    let id = FileId::new();
    let with_file = heads(
        &mut tree,
        &created.heads,
        &[Edit::Create {
            id,
            path: "a.txt".to_owned(),
            executable: false,
            content: text("corpo\n"),
        }],
    );
    (tree, id, with_file)
}

#[test]
fn an_edit_concurrent_with_a_deletion_keeps_the_file_whichever_comes_first() {
    for delete_first in [true, false] {
        let (mut tree, id, base) = tree_with_a_file();
        let delete = [Edit::Delete { id }];
        let edit = [Edit::Write {
            id,
            content: text("corpo editado\n"),
        }];
        let (deleted, edited) = if delete_first {
            let deleted = heads(&mut tree, &base, &delete);
            (deleted, heads(&mut tree, &base, &edit))
        } else {
            let edited = heads(&mut tree, &base, &edit);
            (heads(&mut tree, &base, &delete), edited)
        };

        assert_eq!(tree.files(&deleted).unwrap(), []);
        assert_eq!(
            tree.files(&deleted.concat(&edited)).unwrap(),
            [File {
                id,
                path: "a.txt".to_owned(),
                executable: false,
                content: text("corpo editado\n"),
            }],
            "delete_first = {delete_first}"
        );
    }
}

#[test]
fn a_deletion_after_the_edit_is_seen_deletes_the_file() {
    let (mut tree, id, base) = tree_with_a_file();
    let edited = heads(
        &mut tree,
        &base,
        &[Edit::Write {
            id,
            content: text("corpo editado\n"),
        }],
    );

    let deleted = heads(&mut tree, &edited, &[Edit::Delete { id }]);

    assert_eq!(tree.files(&deleted).unwrap(), []);
}

#[test]
fn reading_or_editing_at_heads_the_tree_does_not_have_is_an_error() {
    let (mut other, id, other_heads) = tree_with_a_file();
    let unknown = heads(&mut other, &other_heads, &[Edit::Delete { id }]);
    let (mut tree, _, _) = tree_with_a_file();

    assert!(tree.files(&unknown).is_err());
    let create = Edit::Create {
        id: FileId::new(),
        path: "b.txt".to_owned(),
        executable: false,
        content: text("b\n"),
    };
    assert!(tree.apply(&unknown, &[create], INFO).is_err());
}

#[test]
fn concurrent_edits_in_different_parts_of_the_same_text_merge_by_character_without_markers() {
    let (mut tree, created) = Tree::create([1; 16], INFO).unwrap();
    let id = FileId::new();
    let base = heads(
        &mut tree,
        &created.heads,
        &[Edit::Create {
            id,
            path: "a.txt".to_owned(),
            executable: false,
            content: text("um\ndois\ntrês\n"),
        }],
    );
    let first = heads(
        &mut tree,
        &base,
        &[Edit::Write {
            id,
            content: text("um, editado\ndois\ntrês\n"),
        }],
    );
    let last = heads(
        &mut tree,
        &base,
        &[Edit::Write {
            id,
            content: text("um\ndois\ntrês, também\n"),
        }],
    );

    let merged = tree.union(&first, &last).unwrap();

    assert_eq!(
        tree.files(&merged).unwrap(),
        [File {
            id,
            path: "a.txt".to_owned(),
            executable: false,
            content: text("um, editado\ndois\ntrês, também\n"),
        }]
    );
    // Mesclar de novo o que já entrou não muda o estado: os heads não guardam ancestrais.
    assert_eq!(tree.union(&merged, &first).unwrap(), merged);
    assert_eq!(tree.union(&base, &merged).unwrap(), merged);
}
