//! As regras de conflito do merge na árvore em memória: o resultado sai da leitura, o mesmo em
//! qualquer instância.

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

fn id(uuid: &str) -> FileId {
    uuid.parse().unwrap()
}

fn create(id: FileId, path: &str, body: &str) -> Edit {
    Edit::Create {
        id,
        path: path.to_owned(),
        executable: false,
        content: text(body),
    }
}

fn file(id: FileId, path: &str, body: &str) -> File {
    File {
        id,
        path: path.to_owned(),
        executable: false,
        content: text(body),
    }
}

/// Um id menor e um maior, que começa por `9f8e7d6c`.
fn low() -> FileId {
    id("1a2b3c4d-0000-4000-8000-000000000000")
}

fn high() -> FileId {
    id("9f8e7d6c-0000-4000-8000-000000000000")
}

/// Cada lado cria os seus arquivos a partir da árvore vazia, sem ver o outro; devolve os dois
/// lados juntos.
fn created_apart(first: &[Edit], second: &[Edit]) -> (Tree, Heads) {
    let (mut tree, created) = Tree::create([1; 16], INFO).unwrap();
    let a = heads(&mut tree, &created.heads, first);
    let b = heads(&mut tree, &created.heads, second);
    let merged = tree.union(&a, &b).unwrap();
    (tree, merged)
}

#[test]
fn two_files_created_at_the_same_path_both_stay_and_the_larger_id_gets_the_suffix() {
    // O de id maior é criado primeiro: a ordem não decide.
    let (tree, merged) = created_apart(
        &[create(high(), "notas.txt", "do agente\n")],
        &[create(low(), "notas.txt", "da pessoa\n")],
    );

    assert_eq!(
        tree.files(&merged).unwrap(),
        [
            file(high(), "notas (conflito 9f8e7d6c).txt", "do agente\n"),
            file(low(), "notas.txt", "da pessoa\n"),
        ]
    );
}

#[test]
fn the_suffix_goes_before_the_extension_of_the_name_and_keeps_the_folder() {
    let paths = [
        "src/lib.rs",
        "Makefile",
        ".gitignore",
        "a.tar.gz",
        "v1.2/notas",
    ];
    // Um arquivo por caminho em cada lado; os ids de um lado começam todos por `first`.
    let side = |first: &str| -> Vec<Edit> {
        paths
            .iter()
            .enumerate()
            .map(|(n, path)| {
                create(
                    id(&format!("{first}-0000-4000-8000-00000000000{n}")),
                    path,
                    "",
                )
            })
            .collect()
    };
    let (tree, merged) = created_apart(&side("9f8e7d6c"), &side("1a2b3c4d"));

    let found: Vec<String> = tree
        .files(&merged)
        .unwrap()
        .into_iter()
        .map(|file| file.path)
        .collect();

    assert_eq!(
        found,
        [
            ".gitignore",
            ".gitignore (conflito 9f8e7d6c)",
            "Makefile",
            "Makefile (conflito 9f8e7d6c)",
            "a.tar (conflito 9f8e7d6c).gz",
            "a.tar.gz",
            "src/lib (conflito 9f8e7d6c).rs",
            "src/lib.rs",
            "v1.2/notas",
            "v1.2/notas (conflito 9f8e7d6c)",
        ]
    );
}

#[test]
fn the_path_with_the_suffix_never_takes_the_path_of_another_file() {
    let taken = id("5c5c5c5c-0000-4000-8000-000000000000");
    let (tree, merged) = created_apart(
        &[
            create(taken, "notas (conflito 9f8e7d6c).txt", "já existia\n"),
            create(high(), "notas.txt", "do agente\n"),
        ],
        &[create(low(), "notas.txt", "da pessoa\n")],
    );

    assert_eq!(
        tree.files(&merged).unwrap(),
        [
            file(high(), "notas (conflito 9f8e7d6c 2).txt", "do agente\n"),
            file(taken, "notas (conflito 9f8e7d6c).txt", "já existia\n"),
            file(low(), "notas.txt", "da pessoa\n"),
        ]
    );
}

#[test]
fn two_files_whose_ids_start_with_the_same_8_hex_get_different_suffixes() {
    let twin = id("9f8e7d6c-ffff-4000-8000-000000000000");
    let (tree, merged) = created_apart(
        &[
            create(twin, "notas.txt", "do outro agente\n"),
            create(high(), "notas.txt", "do agente\n"),
        ],
        &[create(low(), "notas.txt", "da pessoa\n")],
    );

    assert_eq!(
        tree.files(&merged).unwrap(),
        [
            file(twin, "notas (conflito 9f8e7d6c 2).txt", "do outro agente\n"),
            file(high(), "notas (conflito 9f8e7d6c).txt", "do agente\n"),
            file(low(), "notas.txt", "da pessoa\n"),
        ]
    );
}

#[test]
fn the_path_with_the_suffix_never_takes_the_name_of_a_folder() {
    let inside = id("5c5c5c5c-0000-4000-8000-000000000000");
    let (tree, merged) = created_apart(
        &[
            create(inside, "notas (conflito 9f8e7d6c).txt/leia", "na pasta\n"),
            create(high(), "notas.txt", "do agente\n"),
        ],
        &[create(low(), "notas.txt", "da pessoa\n")],
    );

    assert_eq!(
        tree.files(&merged).unwrap(),
        [
            file(high(), "notas (conflito 9f8e7d6c 2).txt", "do agente\n"),
            file(inside, "notas (conflito 9f8e7d6c).txt/leia", "na pasta\n"),
            file(low(), "notas.txt", "da pessoa\n"),
        ]
    );
}
