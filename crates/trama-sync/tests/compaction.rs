//! A árvore em memória: o estado de uma linha do tempo e a compactação num epoch novo.

use trama_core::{FileId, Timestamp};
use trama_sync::{CommitInfo, Content, Edit, Heads, Tree};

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

fn create(id: FileId, path: &str, body: &str) -> Edit {
    Edit::Create {
        id,
        path: path.to_owned(),
        executable: false,
        content: text(body),
    }
}

#[test]
fn heads_that_include_an_ancestor_of_another_head_are_in_the_state_of_that_head() {
    let (mut tree, created) = Tree::create([1; 16], INFO).unwrap();
    let id = FileId::new();
    let first = heads(&mut tree, &created.heads, &[create(id, "a.txt", "um\n")]);
    let second = heads(
        &mut tree,
        &first,
        &[Edit::Write {
            id,
            content: text("dois\n"),
        }],
    );
    let concurrent = heads(&mut tree, &first, &[create(FileId::new(), "b.txt", "b\n")]);

    assert!(tree.same_state(&first.union(&second), &second).unwrap());
    assert!(!tree.same_state(&first, &second).unwrap());
    assert!(
        !tree
            .same_state(&second.union(&concurrent), &second)
            .unwrap()
    );
    assert!(
        tree.same_state(
            &second.union(&concurrent),
            &concurrent.union(&first).union(&second)
        )
        .unwrap()
    );
}
