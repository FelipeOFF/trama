//! Pacotes de mudanças entre instâncias: uma instância exporta as mudanças de uma linha do tempo e
//! outra as importa, sem rede.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use trama_core::{FileId, Timeline, Timestamp};
use trama_db::{
    CompactAvailability, CompactUnavailable, Db, DbError, PackError, PostponeReason, SyncWarning,
};
use trama_sync::{Change, CommitInfo, Content, Edit, File, Pack, Tree, UnsafePath};

fn write(root: &Path, relative: &str, body: impl AsRef<[u8]>) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// O caminho canônico de `name` dentro do diretório temporário do teste, sem criar nada.
fn path(env: &common::Env, name: &str) -> PathBuf {
    fs::canonicalize(env.dir.path()).unwrap().join(name)
}

/// Uma instância com `a.txt`, `src/lib.rs` e um binário sincronizados na linha do tempo principal.
fn synced() -> (common::Env, Timeline) {
    let mut env = common::env();
    let root = env.opened.checkout.root.clone();
    write(&root, "a.txt", "um\ndois\ntrês\n");
    write(&root, "src/lib.rs", "// lib\n");
    write(&root, "imagem.bin", [0xff, 0x00, 0x10]);
    let main = env
        .db
        .sync_checkout(env.opened.checkout.id)
        .unwrap()
        .timeline;
    (env, main)
}

#[test]
fn importing_an_unknown_tree_creates_it_with_a_timeline_that_mirrors_the_origin() {
    let (mut a, main) = synced();
    let mut b = common::env();

    let pack = a.db.export_changes(main.id, None).unwrap();
    let mirror = b.db.import_changes(b.opened.checkout.id, &pack).unwrap();

    assert_eq!((mirror.id, mirror.tree_id), (main.id, main.tree_id));
    assert_eq!(
        b.db.timeline_files(mirror.id).unwrap(),
        a.db.timeline_files(main.id).unwrap()
    );
    assert_eq!(b.db.timelines(main.tree_id).unwrap(), [mirror]);
    let tree = b.db.tree(main.tree_id).unwrap();
    assert_eq!(tree.epoch, a.db.tree(main.tree_id).unwrap().epoch);
    // A árvore nasce no checkout de destino: é o workspace dele que recebe as montagens.
    assert_eq!(tree.checkout_id, b.opened.checkout.id);
}

/// Os hashes das mudanças do pacote.
fn hashes(pack: &Pack) -> BTreeSet<[u8; 32]> {
    pack.changes.iter().map(|change| *change.hash()).collect()
}

#[test]
fn exporting_with_the_heads_of_the_other_side_sends_only_the_changes_it_lacks() {
    let (mut a, main) = synced();
    let mut b = common::env();
    let first = a.db.export_changes(main.id, None).unwrap();
    b.db.import_changes(b.opened.checkout.id, &first).unwrap();
    write(&a.opened.checkout.root, "a.txt", "um\ndois\ntrês\nquatro\n");
    a.db.sync_checkout(a.opened.checkout.id).unwrap();

    let have = b.db.tree_heads(main.tree_id).unwrap();
    let missing = a.db.export_changes(main.id, Some(&have)).unwrap();
    let all = a.db.export_changes(main.id, None).unwrap();

    let (first, missing_pack, all) = (
        Pack::from_bytes(&first).unwrap(),
        Pack::from_bytes(&missing).unwrap(),
        Pack::from_bytes(&all).unwrap(),
    );
    assert_eq!(
        (missing_pack.tree, missing_pack.epoch, missing_pack.timeline),
        (main.tree_id, 0, main.id)
    );
    assert!(!missing_pack.changes.is_empty());
    assert!(hashes(&missing_pack).is_disjoint(&hashes(&first)));
    assert_eq!(
        hashes(&all),
        &hashes(&first) | &hashes(&missing_pack),
        "todas são as que o outro lado já tinha mais as que faltavam"
    );
    // O binário já está do outro lado.
    assert!(missing_pack.blobs.is_empty());
    assert_eq!(all.blobs.len(), 1);

    b.db.import_changes(b.opened.checkout.id, &missing).unwrap();
    assert_eq!(
        b.db.timeline_files(main.id).unwrap(),
        a.db.timeline_files(main.id).unwrap()
    );
}

#[test]
fn a_package_without_the_changes_it_depends_on_is_refused_without_recording_anything() {
    let (mut a, main) = synced();
    let mut b = common::env();
    let have = a.db.tree_heads(main.tree_id).unwrap();
    write(&a.opened.checkout.root, "a.txt", "editado\n");
    a.db.sync_checkout(a.opened.checkout.id).unwrap();
    // Só a edição nova, para uma instância que não tem o resto da árvore.
    let partial = a.db.export_changes(main.id, Some(&have)).unwrap();

    let error =
        b.db.import_changes(b.opened.checkout.id, &partial)
            .unwrap_err();

    assert!(
        matches!(
            error,
            DbError::InvalidPack(PackError::MissingChanges { .. })
        ),
        "{error:?}"
    );
    assert!(matches!(
        b.db.tree(main.tree_id),
        Err(DbError::NotFound { .. })
    ));
}

#[test]
fn after_a_package_is_exchanged_the_tree_is_shared_on_both_sides_and_does_not_compact() {
    let (mut a, main) = synced();
    let mut b = common::env();
    assert!(!a.db.tree(main.tree_id).unwrap().shared);
    assert_eq!(
        a.db.compact_availability(main.tree_id).unwrap(),
        CompactAvailability::Available
    );

    let pack = a.db.export_changes(main.id, None).unwrap();
    b.db.import_changes(b.opened.checkout.id, &pack).unwrap();

    for db in [&a.db, &b.db] {
        assert!(db.tree(main.tree_id).unwrap().shared);
        assert_eq!(
            db.compact_availability(main.tree_id).unwrap(),
            CompactAvailability::Unavailable(CompactUnavailable::Shared { tree: main.tree_id })
        );
    }
}

/// Uma cópia do banco da instância, como um backup restaurado, aberta como outra instância.
fn backup(env: &common::Env) -> Db {
    let copy = env.dir.path().join("backup.db");
    for suffix in ["", "-wal"] {
        let from = PathBuf::from(format!("{}{suffix}", env.db_path().display()));
        if from.exists() {
            fs::copy(&from, format!("{}{suffix}", copy.display())).unwrap();
        }
    }
    Db::open(&copy, env.clock.clone()).unwrap()
}

#[test]
fn a_package_from_another_epoch_is_refused_with_a_typed_error_without_recording_anything() {
    let (mut a, main) = synced();
    // Uma árvore compartilhada não compacta: dois epochs da mesma árvore só existem quando um
    // banco volta de um backup de antes da compactação.
    let mut old = backup(&a);
    a.db.compact_tree(main.tree_id).unwrap();
    let before = (
        a.db.tree(main.tree_id).unwrap(),
        a.db.timelines(main.tree_id).unwrap(),
        a.db.timeline_files(main.id).unwrap(),
    );
    let stale = old.export_changes(main.id, None).unwrap();

    let error =
        a.db.import_changes(a.opened.checkout.id, &stale)
            .unwrap_err();

    assert!(
        matches!(
            error,
            DbError::OtherEpoch { tree, pack: 0, local: 1 } if tree == main.tree_id
        ),
        "{error:?}"
    );
    let after = (
        a.db.tree(main.tree_id).unwrap(),
        a.db.timelines(main.tree_id).unwrap(),
        a.db.timeline_files(main.id).unwrap(),
    );
    assert_eq!(after, before);
    assert!(!after.0.shared);

    // O mesmo no outro sentido: um pacote de um epoch que a instância ainda não tem.
    let newer = a.db.export_changes(main.id, None).unwrap();
    let old_files = old.timeline_files(main.id).unwrap();
    let error = old
        .import_changes(a.opened.checkout.id, &newer)
        .unwrap_err();
    assert!(
        matches!(
            error,
            DbError::OtherEpoch {
                pack: 1,
                local: 0,
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(old.timeline_files(main.id).unwrap(), old_files);
    assert_eq!(old.tree(main.tree_id).unwrap().epoch, 0);
}

const TAMPERED: CommitInfo<'static> = CommitInfo {
    message: "adulterado",
    time: Timestamp::from_millis(0),
};

/// O pacote de uma instância maliciosa: as mudanças de `exported` e mais uma, feita nos heads dele
/// com as edições que `edits` decide a partir dos arquivos.
fn tampered(exported: &[u8], edits: impl FnOnce(&[File]) -> Vec<Edit>) -> Vec<u8> {
    let mut pack = Pack::from_bytes(exported).unwrap();
    let changes: Vec<&[u8]> = pack.changes.iter().map(Change::bytes).collect();
    let mut tree = Tree::load(&changes, [9; 16]).unwrap();
    let edits = edits(&tree.files(&pack.heads).unwrap());
    let commit = tree.apply(&pack.heads, &edits, TAMPERED).unwrap().unwrap();
    pack.changes.push(commit.change);
    pack.heads = commit.heads;
    pack.to_bytes().unwrap()
}

/// O id do arquivo no caminho.
fn file_at(files: &[File], path: &str) -> FileId {
    files.iter().find(|file| file.path == path).unwrap().id
}

#[test]
fn a_package_that_writes_outside_the_checkout_is_refused_whole_without_recording_anything() {
    let (mut a, main) = synced();
    let mut b = common::env();
    let exported = a.db.export_changes(main.id, None).unwrap();
    b.db.import_changes(b.opened.checkout.id, &exported)
        .unwrap();
    let copy = b.db.mount_timeline(main.id, &path(&b, "copia")).unwrap();
    let before = (
        b.db.tree_heads(main.tree_id).unwrap(),
        b.db.timeline_files(main.id).unwrap(),
    );
    // Uma edição legítima junto com a que escaparia do checkout: nenhuma das duas entra.
    let escaping = tampered(&exported, |files| {
        vec![
            Edit::Write {
                id: file_at(files, "a.txt"),
                content: Content::Text("legítima\n".to_owned()),
            },
            Edit::Rename {
                id: file_at(files, "src/lib.rs"),
                path: "../fora.rs".to_owned(),
            },
        ]
    });

    let error =
        b.db.import_changes(b.opened.checkout.id, &escaping)
            .unwrap_err();

    assert!(
        matches!(
            &error,
            DbError::InvalidPack(PackError::Path { path, problem: UnsafePath::Parent })
                if path == "../fora.rs"
        ),
        "{error:?}"
    );
    assert_eq!(
        (
            b.db.tree_heads(main.tree_id).unwrap(),
            b.db.timeline_files(main.id).unwrap(),
        ),
        before
    );
    b.db.sync_checkout(copy.id).unwrap();
    assert_eq!(
        fs::read_to_string(copy.root.join("a.txt")).unwrap(),
        "um\ndois\ntrês\n"
    );
    assert!(!path(&b, "fora.rs").exists());
}

#[test]
fn a_package_of_an_unknown_tree_that_touches_git_is_refused_and_creates_no_tree() {
    let (mut a, main) = synced();
    let mut b = common::env();
    let exported = a.db.export_changes(main.id, None).unwrap();
    let hook = tampered(&exported, |_| {
        vec![Edit::Create {
            id: FileId::new(),
            path: "src/.git/hooks/pre-commit".to_owned(),
            executable: true,
            content: Content::Text("#!/bin/sh\n".to_owned()),
        }]
    });

    let error =
        b.db.import_changes(b.opened.checkout.id, &hook)
            .unwrap_err();

    assert!(
        matches!(
            error,
            DbError::InvalidPack(PackError::Path {
                problem: UnsafePath::Git,
                ..
            })
        ),
        "{error:?}"
    );
    assert!(matches!(
        b.db.tree(main.tree_id),
        Err(DbError::NotFound { .. })
    ));
}

#[test]
fn a_package_whose_timeline_belongs_to_another_tree_here_is_refused() {
    let (mut a, main) = synced();
    let (mut b, other) = synced();
    let mut pack = Pack::from_bytes(&a.db.export_changes(main.id, None).unwrap()).unwrap();
    pack.timeline = other.id;
    let before = b.db.timeline_files(other.id).unwrap();

    let error =
        b.db.import_changes(b.opened.checkout.id, &pack.to_bytes().unwrap())
            .unwrap_err();

    assert!(
        matches!(
            error,
            DbError::InvalidPack(PackError::TimelineOfOtherTree { timeline }) if timeline == other.id
        ),
        "{error:?}"
    );
    assert_eq!(b.db.timeline_files(other.id).unwrap(), before);
    assert!(matches!(
        b.db.tree(main.tree_id),
        Err(DbError::NotFound { .. })
    ));
}

#[cfg(unix)]
#[test]
fn a_file_under_a_folder_that_is_a_symlink_on_disk_is_not_written_through_it() {
    let (mut a, main) = synced();
    let mut b = common::env();
    let exported = a.db.export_changes(main.id, None).unwrap();
    b.db.import_changes(b.opened.checkout.id, &exported)
        .unwrap();
    let copy = b.db.mount_timeline(main.id, &path(&b, "copia")).unwrap();
    // Na cópia, `pasta` é um link para um diretório fora do checkout; o sync o guarda como link.
    let outside = path(&b, "fora");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, copy.root.join("pasta")).unwrap();
    b.db.sync_checkout(copy.id).unwrap();
    // Um pacote com um arquivo dentro de `pasta`, que no disco da cópia é o link.
    let inside = tampered(&exported, |_| {
        vec![Edit::Create {
            id: FileId::new(),
            path: "pasta/x.txt".to_owned(),
            executable: false,
            content: Content::Text("x\n".to_owned()),
        }]
    });
    b.db.import_changes(b.opened.checkout.id, &inside).unwrap();

    let synced = b.db.sync_checkout(copy.id).unwrap();

    assert!(
        synced.warnings.contains(&SyncWarning::Postponed {
            checkout: copy.id,
            path: PathBuf::from("pasta/x.txt"),
            reason: PostponeReason::ThroughLink {
                folder: "pasta".to_owned()
            },
        }),
        "{:?}",
        synced.warnings
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert!(
        fs::symlink_metadata(copy.root.join("pasta"))
            .unwrap()
            .is_symlink()
    );
}

#[cfg(unix)]
#[test]
fn a_link_written_in_the_same_sync_is_not_followed_by_the_files_under_it() {
    let (mut a, main) = synced();
    let mut b = common::env();
    let exported = a.db.export_changes(main.id, None).unwrap();
    b.db.import_changes(b.opened.checkout.id, &exported)
        .unwrap();
    let copy = b.db.mount_timeline(main.id, &path(&b, "copia")).unwrap();
    let outside = path(&b, "fora");
    fs::create_dir(&outside).unwrap();
    // O link e o arquivo debaixo dele chegam juntos, e a escrita do link vem antes.
    let both = tampered(&exported, |_| {
        vec![
            Edit::Create {
                id: FileId::new(),
                path: "pasta".to_owned(),
                executable: false,
                content: Content::Link(outside.to_str().unwrap().to_owned()),
            },
            Edit::Create {
                id: FileId::new(),
                path: "pasta/x.txt".to_owned(),
                executable: false,
                content: Content::Text("x\n".to_owned()),
            },
        ]
    });
    b.db.import_changes(b.opened.checkout.id, &both).unwrap();

    let synced = b.db.sync_checkout(copy.id).unwrap();

    assert_eq!(
        synced.warnings,
        [SyncWarning::Postponed {
            checkout: copy.id,
            path: PathBuf::from("pasta/x.txt"),
            reason: PostponeReason::ThroughLink {
                folder: "pasta".to_owned()
            },
        }]
    );
    assert_eq!(fs::read_link(copy.root.join("pasta")).unwrap(), outside);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn the_mirrored_timeline_mounts_in_a_new_directory_of_the_destination_workspace() {
    let (mut a, main) = synced();
    let mut b = common::env();
    let pack = a.db.export_changes(main.id, None).unwrap();
    let mirror = b.db.import_changes(b.opened.checkout.id, &pack).unwrap();

    let mounted = b.db.mount_timeline(mirror.id, &path(&b, "copia")).unwrap();

    assert_eq!(mounted.workspace_id, b.opened.workspace.id);
    assert_eq!(
        fs::read_to_string(mounted.root.join("a.txt")).unwrap(),
        "um\ndois\ntrês\n"
    );
    assert_eq!(
        fs::read(mounted.root.join("imagem.bin")).unwrap(),
        [0xff, 0x00, 0x10]
    );
}
