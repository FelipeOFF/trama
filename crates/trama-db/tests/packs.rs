//! Pacotes de mudanças entre instâncias: uma instância exporta as mudanças de uma linha do tempo e
//! outra as importa, sem rede.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use trama_core::Timeline;
use trama_db::{CompactAvailability, CompactUnavailable, Db, DbError, PackError};
use trama_sync::Pack;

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
