//! As regras de conflito do merge na árvore em memória: o resultado sai da leitura, o mesmo em
//! qualquer instância.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use trama_core::{FileId, Timestamp, TreeId};
use trama_sync::{Change, Commit, CommitInfo, Content, ContentHash, Edit, File, Heads, Tree};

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

/// Os arquivos depois de cada lado criar os seus, nos dois sentidos: o resultado tem de ser o
/// mesmo, seja qual for o lado de cada arquivo.
fn created_apart_both_ways(first: &[Edit], second: &[Edit]) -> Vec<File> {
    let (tree, merged) = created_apart(first, second);
    let one = tree.files(&merged).unwrap();
    let (tree, merged) = created_apart(second, first);
    assert_eq!(
        one,
        tree.files(&merged).unwrap(),
        "o sentido mudou o resultado"
    );
    one
}

#[test]
fn two_files_whose_paths_differ_only_in_case_collide_and_the_larger_id_gets_the_suffix() {
    assert_eq!(
        created_apart_both_ways(
            &[create(high(), "Notas.txt", "do agente\n")],
            &[create(low(), "notas.txt", "da pessoa\n")],
        ),
        [
            file(high(), "Notas (conflito 9f8e7d6c).txt", "do agente\n"),
            file(low(), "notas.txt", "da pessoa\n"),
        ]
    );
    assert_eq!(
        created_apart_both_ways(
            &[create(high(), "notas.txt", "do agente\n")],
            &[create(low(), "NOTAS.TXT", "da pessoa\n")],
        ),
        [
            file(low(), "NOTAS.TXT", "da pessoa\n"),
            file(high(), "notas (conflito 9f8e7d6c).txt", "do agente\n"),
        ]
    );
}

#[test]
fn two_files_whose_folders_differ_only_in_case_collide_in_the_joined_folder() {
    // As pastas viram uma, com a grafia do menor id, e só então os dois caminhos colidem.
    assert_eq!(
        created_apart_both_ways(
            &[create(high(), "Docs/Guia/leia.md", "do agente\n")],
            &[create(low(), "docs/guia/leia.md", "da pessoa\n")],
        ),
        [
            file(
                high(),
                "docs/guia/leia (conflito 9f8e7d6c).md",
                "do agente\n"
            ),
            file(low(), "docs/guia/leia.md", "da pessoa\n"),
        ]
    );
}

#[test]
fn the_path_with_the_suffix_never_takes_a_path_that_differs_only_in_case() {
    let taken = id("5c5c5c5c-0000-4000-8000-000000000000");
    let inside = id("6d6d6d6d-0000-4000-8000-000000000000");
    assert_eq!(
        created_apart_both_ways(
            &[
                create(taken, "NOTAS (CONFLITO 9F8E7D6C).TXT", "já existia\n"),
                create(inside, "Notas (Conflito 9f8e7d6c 2).txt/leia", "na pasta\n"),
                create(high(), "Notas.txt", "do agente\n"),
            ],
            &[create(low(), "notas.txt", "da pessoa\n")],
        ),
        [
            file(taken, "NOTAS (CONFLITO 9F8E7D6C).TXT", "já existia\n"),
            file(inside, "Notas (Conflito 9f8e7d6c 2).txt/leia", "na pasta\n"),
            file(high(), "Notas (conflito 9f8e7d6c 3).txt", "do agente\n"),
            file(low(), "notas.txt", "da pessoa\n"),
        ]
    );
}

#[test]
fn folders_that_differ_only_in_case_become_one_with_the_spelling_of_the_smallest_id() {
    assert_eq!(
        created_apart_both_ways(
            &[create(high(), "docs/y.md", "do agente\n")],
            &[create(low(), "Docs/x.md", "da pessoa\n")],
        ),
        [
            file(low(), "Docs/x.md", "da pessoa\n"),
            file(high(), "Docs/y.md", "do agente\n"),
        ]
    );
    assert_eq!(
        created_apart_both_ways(
            &[create(high(), "Docs/x.md", "do agente\n")],
            &[create(low(), "docs/y.md", "da pessoa\n")],
        ),
        [
            file(high(), "docs/x.md", "do agente\n"),
            file(low(), "docs/y.md", "da pessoa\n"),
        ]
    );
}

#[test]
fn each_level_of_a_folder_takes_the_spelling_of_the_smallest_id_that_goes_through_it() {
    let middle = id("5c5c5c5c-0000-4000-8000-000000000000");
    assert_eq!(
        created_apart_both_ways(
            &[
                create(middle, "DOCS/GUIA/Novo/w.md", "w\n"),
                create(high(), "docs/guia/NOVO/z.md", "z\n"),
            ],
            &[create(low(), "Docs/guia/x.md", "x\n")],
        ),
        [
            file(middle, "Docs/guia/Novo/w.md", "w\n"),
            file(high(), "Docs/guia/Novo/z.md", "z\n"),
            file(low(), "Docs/guia/x.md", "x\n"),
        ]
    );
}

#[test]
fn the_suffix_lasts_while_the_path_is_disputed() {
    let (mut tree, merged) = created_apart(
        &[create(high(), "notas.txt", "do agente\n")],
        &[create(low(), "notas.txt", "da pessoa\n")],
    );

    let alone = heads(&mut tree, &merged, &[Edit::Delete { id: low() }]);

    assert_eq!(
        tree.files(&alone).unwrap(),
        [file(high(), "notas.txt", "do agente\n")]
    );
}

#[test]
fn compacting_keeps_both_files_at_the_same_paths() {
    let (tree, merged) = created_apart(
        &[create(high(), "notas.txt", "do agente\n")],
        &[create(low(), "notas.txt", "da pessoa\n")],
    );

    let epoch = tree.compact(&merged, TreeId::new(), 1).unwrap();

    let compacted = Tree::load(&[epoch.change.bytes()], [3; 16]).unwrap();
    assert_eq!(
        compacted.files(&epoch.heads).unwrap(),
        [
            file(high(), "notas (conflito 9f8e7d6c).txt", "do agente\n"),
            file(low(), "notas.txt", "da pessoa\n"),
        ]
    );
}

/// Duas instâncias da mesma árvore depois de `first`: a segunda carregou as mudanças da primeira e
/// grava com o próprio actor. Devolve as duas, os heads em comum e o histórico até eles.
fn two_instances(first: Edit) -> (Tree, Tree, Heads, Vec<Change>) {
    let (mut here, created) = Tree::create([1; 16], INFO).unwrap();
    let base = here.apply(&created.heads, &[first], INFO).unwrap().unwrap();
    let history = vec![created.change, base.change];
    let bytes: Vec<&[u8]> = history.iter().map(Change::bytes).collect();
    let there = Tree::load(&bytes, [2; 16]).unwrap();
    (here, there, base.heads, history)
}

fn commit(tree: &mut Tree, at: &Heads, edits: &[Edit]) -> Commit {
    tree.apply(at, edits, INFO).unwrap().unwrap()
}

/// Os arquivos depois de juntar a mudança de cada instância: o histórico inteiro carregado em
/// ordens opostas, cada vez com outro actor, tem de dar o mesmo resultado.
fn converged(history: &[Change], here: &Commit, there: &Commit) -> Vec<File> {
    let mut all: Vec<&[u8]> = history.iter().map(Change::bytes).collect();
    all.extend([here.change.bytes(), there.change.bytes()]);
    let merged = here.heads.concat(&there.heads);
    let one = Tree::load(&all, [3; 16]).unwrap().files(&merged).unwrap();
    all.reverse();
    let other = Tree::load(&all, [4; 16]).unwrap().files(&merged).unwrap();
    assert_eq!(one, other, "as instâncias chegaram a resultados diferentes");
    one
}

#[test]
fn concurrent_renames_of_the_same_file_end_at_one_path_the_same_in_any_instance() {
    let id = low();
    let (mut here, mut there, base, history) = two_instances(create(id, "a.txt", "corpo\n"));
    let rename = |path: &str| Edit::Rename {
        id,
        path: path.to_owned(),
    };
    let to_b = commit(&mut here, &base, &[rename("b.txt")]);
    let to_c = commit(&mut there, &base, &[rename("c.txt")]);

    let files = converged(&history, &to_b, &to_c);

    assert!(
        matches!(files.as_slice(), [only] if only.id == id && (only.path == "b.txt" || only.path == "c.txt")),
        "{files:?}"
    );
    assert_eq!(files, converged(&history, &to_c, &to_b));
}

#[test]
fn a_rename_concurrent_with_an_edit_ends_with_the_file_renamed_and_edited() {
    let id = low();
    let (mut here, mut there, base, history) = two_instances(create(id, "a.txt", "corpo\n"));
    let renamed = commit(
        &mut here,
        &base,
        &[Edit::Rename {
            id,
            path: "docs/a.txt".to_owned(),
        }],
    );
    let edited = commit(
        &mut there,
        &base,
        &[Edit::Write {
            id,
            content: text("corpo editado\n"),
        }],
    );

    assert_eq!(
        converged(&history, &renamed, &edited),
        [file(id, "docs/a.txt", "corpo editado\n")]
    );
}

#[test]
fn concurrent_edits_of_a_binary_end_with_one_winner_the_same_in_any_instance() {
    let id = low();
    let binary = |bytes: &[u8]| Content::Binary(ContentHash::of(bytes));
    let (mut here, mut there, base, history) = two_instances(Edit::Create {
        id,
        path: "imagem.bin".to_owned(),
        executable: false,
        content: binary(&[0xff, 0]),
    });
    let write = |bytes: &[u8]| Edit::Write {
        id,
        content: binary(bytes),
    };
    let mine = commit(&mut here, &base, &[write(&[0xff, 1])]);
    let theirs = commit(&mut there, &base, &[write(&[0xff, 2])]);

    let files = converged(&history, &mine, &theirs);

    assert!(
        matches!(files.as_slice(), [only]
            if only.path == "imagem.bin"
                && [binary(&[0xff, 1]), binary(&[0xff, 2])].contains(&only.content)),
        "{files:?}"
    );
    assert_eq!(files, converged(&history, &theirs, &mine));
}
