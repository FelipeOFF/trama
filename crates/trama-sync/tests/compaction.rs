//! A árvore em memória: o estado de uma linha do tempo e a compactação num epoch novo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use trama_core::{FileId, Timestamp, TreeId};
use trama_sync::{CommitInfo, Content, ContentHash, Edit, File, Heads, SyncError, Tree};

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

    assert!(tree.same_state(&first.concat(&second), &second).unwrap());
    assert!(!tree.same_state(&first, &second).unwrap());
    assert!(
        !tree
            .same_state(&second.concat(&concurrent), &second)
            .unwrap()
    );
    assert!(
        tree.same_state(
            &second.concat(&concurrent),
            &concurrent.concat(&first).concat(&second)
        )
        .unwrap()
    );
}

/// Os arquivos do estado que as duas árvores do teste de determinismo alcançam.
struct Ids {
    readme: FileId,
    script: FileId,
    image: FileId,
    link: FileId,
}

fn image() -> Content {
    Content::Binary(ContentHash::of(&[0xff, 0x00, 0x10]))
}

/// Uma árvore que chega ao estado em vários passos, com renomeação, exclusão e edições.
fn edited_in_steps(ids: &Ids) -> (Tree, Heads) {
    let (mut tree, created) = Tree::create([1; 16], INFO).unwrap();
    let gone = FileId::new();
    let first = heads(
        &mut tree,
        &created.heads,
        &[
            create(ids.readme, "README.md", "rascunho\n"),
            create(gone, "apagado.txt", "some\n"),
            create(ids.script, "run.sh", "#!/bin/sh\n"),
        ],
    );
    let second = heads(
        &mut tree,
        &first,
        &[
            Edit::Write {
                id: ids.readme,
                content: text("olá\n"),
            },
            Edit::Delete { id: gone },
            Edit::Rename {
                id: ids.script,
                path: "bin/run.sh".to_owned(),
            },
            Edit::Create {
                id: ids.image,
                path: "imagem.bin".to_owned(),
                executable: false,
                content: image(),
            },
        ],
    );
    let last = heads(
        &mut tree,
        &second,
        &[
            Edit::SetExecutable {
                id: ids.script,
                executable: true,
            },
            Edit::Create {
                id: ids.link,
                path: "leia".to_owned(),
                executable: false,
                content: Content::Link("README.md".to_owned()),
            },
        ],
    );
    (tree, last)
}

/// Outra árvore, com outro actor e outro instante, que chega ao mesmo estado numa mudança só, com
/// os arquivos criados noutra ordem.
fn created_at_once(ids: &Ids) -> (Tree, Heads) {
    let info = CommitInfo {
        message: "outra instância",
        time: Timestamp::from_millis(5_000_000),
    };
    let (mut tree, created) = Tree::create([2; 16], info).unwrap();
    let edits = [
        Edit::Create {
            id: ids.link,
            path: "leia".to_owned(),
            executable: false,
            content: Content::Link("README.md".to_owned()),
        },
        Edit::Create {
            id: ids.image,
            path: "imagem.bin".to_owned(),
            executable: false,
            content: image(),
        },
        Edit::Create {
            id: ids.script,
            path: "bin/run.sh".to_owned(),
            executable: true,
            content: text("#!/bin/sh\n"),
        },
        create(ids.readme, "README.md", "olá\n"),
    ];
    let at = tree
        .apply(&created.heads, &edits, info)
        .unwrap()
        .unwrap()
        .heads;
    (tree, at)
}

#[test]
fn two_trees_in_the_same_state_compact_into_the_same_epoch_byte_for_byte() {
    let ids = Ids {
        readme: FileId::new(),
        script: FileId::new(),
        image: FileId::new(),
        link: FileId::new(),
    };
    let (steps, steps_at) = edited_in_steps(&ids);
    let (once, once_at) = created_at_once(&ids);
    assert_eq!(
        steps.files(&steps_at).unwrap(),
        once.files(&once_at).unwrap()
    );
    let tree = TreeId::new();

    let epoch = steps.compact(&steps_at, tree, 1).unwrap();

    assert_eq!(epoch, once.compact(&once_at, tree, 1).unwrap());
    // O actor do epoch sai do id da árvore e do número do epoch.
    assert_ne!(epoch, steps.compact(&steps_at, tree, 2).unwrap());
    assert_ne!(epoch, steps.compact(&steps_at, TreeId::new(), 1).unwrap());
}

#[test]
fn the_epoch_alone_has_the_live_files_with_their_ids_and_forgets_the_deleted_ones() {
    let (mut tree, created) = Tree::create([1; 16], INFO).unwrap();
    let (kept, gone) = (FileId::new(), FileId::new());
    let both = heads(
        &mut tree,
        &created.heads,
        &[create(kept, "a.txt", "um\n"), create(gone, "b.txt", "b\n")],
    );
    let at = heads(&mut tree, &both, &[Edit::Delete { id: gone }]);

    let epoch = tree.compact(&at, TreeId::new(), 1).unwrap();

    // Só a mudança do epoch, sem as anteriores, já dá os arquivos vivos.
    let mut compacted = Tree::load(&[epoch.change.bytes()], [3; 16]).unwrap();
    assert_eq!(
        compacted.files(&epoch.heads).unwrap(),
        tree.files(&at).unwrap()
    );
    let unknown = compacted.apply(&epoch.heads, &[Edit::Delete { id: gone }], INFO);
    assert!(matches!(unknown, Err(SyncError::UnknownFile(id)) if id == gone));
    // O arquivo vivo segue o mesmo modelo: a edição vence a exclusão concorrente.
    let edited = heads(
        &mut compacted,
        &epoch.heads,
        &[Edit::Write {
            id: kept,
            content: text("um, editado\n"),
        }],
    );
    let deleted = heads(&mut compacted, &epoch.heads, &[Edit::Delete { id: kept }]);
    assert_eq!(
        compacted.files(&edited.concat(&deleted)).unwrap(),
        [File {
            id: kept,
            path: "a.txt".to_owned(),
            executable: false,
            content: text("um, editado\n"),
        }]
    );
}
