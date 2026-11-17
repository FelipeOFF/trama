//! Arquivar linha do tempo e compactar a árvore: arquivar tira uma linha do tempo não montada das
//! vivas, e a compactação corta o histórico num epoch novo quando todas as vivas estão no mesmo
//! estado.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use trama_core::Timeline;
use trama_db::{
    ArchiveAvailability, ArchiveUnavailable, CompactAvailability, CompactUnavailable, DbError,
    MountAvailability, MountUnavailable,
};

fn write(root: &Path, relative: &str, body: impl AsRef<[u8]>) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// O caminho canônico de `name` dentro do diretório temporário do teste, sem criar nada.
fn path(env: &common::Env, name: &str) -> PathBuf {
    fs::canonicalize(env.dir.path()).unwrap().join(name)
}

/// O workspace de `common::env`, com `a.txt` e `src/lib.rs` sincronizados na linha do tempo
/// principal.
fn synced() -> (common::Env, Timeline) {
    let mut env = common::env();
    let root = env.opened.checkout.root.clone();
    write(&root, "a.txt", "um\n");
    write(&root, "src/lib.rs", "// lib\n");
    let main = env
        .db
        .sync_checkout(env.opened.checkout.id)
        .unwrap()
        .timeline;
    (env, main)
}

#[test]
fn archiving_a_timeline_that_is_not_mounted_takes_it_out_of_the_live_timelines() {
    let (mut env, main) = synced();
    let fork = env.db.fork_timeline(main.id).unwrap();
    assert_eq!(
        env.db.archive_availability(fork.id).unwrap(),
        ArchiveAvailability::Available
    );

    let archived = env.db.archive_timeline(fork.id).unwrap();

    assert_eq!(
        archived,
        Timeline {
            archived: true,
            ..fork.clone()
        }
    );
    assert_eq!(env.db.timelines(main.tree_id).unwrap(), [main, archived]);
}

#[test]
fn archiving_a_mounted_timeline_is_unavailable_with_the_reason_and_records_nothing() {
    let (mut env, main) = synced();
    let checkout = env.opened.checkout.id;
    let fork = env.db.fork_timeline(main.id).unwrap();
    let mounted = env
        .db
        .mount_timeline(fork.id, &path(&env, "agente"))
        .unwrap();

    for (timeline, checkout) in [(&main, checkout), (&fork, mounted.id)] {
        let reason = ArchiveUnavailable::Mounted {
            timeline: timeline.id,
            checkout,
        };
        assert_eq!(
            env.db.archive_availability(timeline.id).unwrap(),
            ArchiveAvailability::Unavailable(reason.clone())
        );
        assert!(matches!(
            env.db.archive_timeline(timeline.id),
            Err(DbError::ArchiveUnavailable(found)) if found == reason
        ));
    }
    assert_eq!(env.db.timelines(main.tree_id).unwrap(), [main, fork]);
}

#[test]
fn an_archived_timeline_cannot_be_mounted_and_the_mount_records_nothing() {
    let (mut env, main) = synced();
    let fork = env.db.fork_timeline(main.id).unwrap();
    env.db.archive_timeline(fork.id).unwrap();
    let dir = path(&env, "agente");
    let reason = MountUnavailable::Archived { timeline: fork.id };

    assert_eq!(
        env.db.mount_availability(fork.id, &dir).unwrap(),
        MountAvailability::Unavailable(reason.clone())
    );
    assert!(matches!(
        env.db.mount_timeline(fork.id, &dir),
        Err(DbError::MountUnavailable(found)) if found == reason
    ));
    assert!(!dir.exists());
    assert_eq!(
        env.db.checkouts(env.opened.checkout.workspace_id).unwrap(),
        [env.opened.checkout.clone()]
    );
}

#[test]
fn compaction_is_available_when_all_live_timelines_are_in_the_same_state() {
    let (mut env, main) = synced();
    env.db.fork_timeline(main.id).unwrap();

    assert_eq!(
        env.db.compact_availability(main.tree_id).unwrap(),
        CompactAvailability::Available
    );
}

#[test]
fn compaction_waits_for_a_live_timeline_in_another_state_until_it_is_archived() {
    let (mut env, main) = synced();
    let fork = env.db.fork_timeline(main.id).unwrap();
    let late = env.db.fork_timeline(main.id).unwrap();
    write(&env.opened.checkout.root, "a.txt", "um, editado\n");
    env.db.sync_checkout(env.opened.checkout.id).unwrap();

    assert_eq!(
        env.db.compact_availability(main.tree_id).unwrap(),
        CompactAvailability::Unavailable(CompactUnavailable::Diverged {
            tree: main.tree_id,
            reference: main.id,
            diverged: vec![fork.id, late.id],
        })
    );

    env.db.archive_timeline(fork.id).unwrap();
    env.db.archive_timeline(late.id).unwrap();
    assert_eq!(
        env.db.compact_availability(main.tree_id).unwrap(),
        CompactAvailability::Available
    );
}

#[test]
fn a_tree_that_exchanged_a_package_with_another_instance_does_not_compact() {
    let (mut env, main) = synced();
    // O pacote de mudanças ainda não existe; a árvore fica compartilhada direto no banco.
    rusqlite::Connection::open(env.db_path())
        .unwrap()
        .execute(
            "UPDATE trees SET shared = 1 WHERE id = ?1",
            [main.tree_id.as_bytes()],
        )
        .unwrap();
    // Compartilhada pesa mais que linhas do tempo em estados diferentes.
    env.db.fork_timeline(main.id).unwrap();
    write(&env.opened.checkout.root, "a.txt", "um, editado\n");
    env.db.sync_checkout(env.opened.checkout.id).unwrap();

    assert_eq!(
        env.db.compact_availability(main.tree_id).unwrap(),
        CompactAvailability::Unavailable(CompactUnavailable::Shared { tree: main.tree_id })
    );
}

#[test]
fn a_tree_without_a_live_timeline_does_not_compact() {
    let mut env = common::env();
    let root = env.opened.checkout.root.clone();
    common::git(&root, &["init", "-q"]);
    write(&root, "README.md", "olá\n");
    common::git(&root, &["add", "--", "README.md"]);
    common::git(&root, &["commit", "-q", "--no-verify", "-m", "primeiro"]);
    let checkout = env.db.open_dir(&root).unwrap().checkout.id;
    // A linha do tempo principal de uma revisão não fica montada, então pode ser arquivada.
    let main = env.db.tree_from_git_revision(checkout, "HEAD").unwrap();
    env.db.archive_timeline(main.id).unwrap();

    assert_eq!(
        env.db.compact_availability(main.tree_id).unwrap(),
        CompactAvailability::Unavailable(CompactUnavailable::NoLiveTimeline { tree: main.tree_id })
    );
}
