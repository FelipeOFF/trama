//! Arquivar linha do tempo e compactar a árvore: arquivar tira uma linha do tempo não montada das
//! vivas, e a compactação corta o histórico num epoch novo quando todas as vivas estão no mesmo
//! estado.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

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

/// O que o disco tem abaixo de `root`, sem seguir links: por caminho relativo, o conteúdo (ou o
/// alvo do link) e o mtime.
fn disk(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, SystemTime)> {
    fn visit(root: &Path, dir: &Path, found: &mut BTreeMap<PathBuf, (Vec<u8>, SystemTime)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            let content = if metadata.is_dir() {
                visit(root, &path, found);
                continue;
            } else if metadata.is_symlink() {
                fs::read_link(&path)
                    .unwrap()
                    .into_os_string()
                    .into_encoded_bytes()
            } else {
                fs::read(&path).unwrap()
            };
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            found.insert(relative, (content, metadata.modified().unwrap()));
        }
    }
    let mut found = BTreeMap::new();
    visit(root, root, &mut found);
    found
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

#[test]
fn compacting_starts_an_epoch_with_the_current_state_and_drops_the_archived_timelines() {
    let (mut env, main) = synced();
    let checkout = env.opened.checkout.clone();
    // Uma linha do tempo que fica para trás e é arquivada, e outra no estado da principal, montada.
    let behind = env.db.fork_timeline(main.id).unwrap();
    write(&checkout.root, "a.txt", "um, editado\n");
    fs::remove_file(checkout.root.join("src/lib.rs")).unwrap();
    write(&checkout.root, "imagem.bin", [0xff, 0x00, 0x10]);
    env.db.sync_checkout(checkout.id).unwrap();
    env.db.archive_timeline(behind.id).unwrap();
    let fork = env.db.fork_timeline(main.id).unwrap();
    let agent = env
        .db
        .mount_timeline(fork.id, &path(&env, "agente"))
        .unwrap();
    let before = env.db.tree(main.tree_id).unwrap();
    let files = env.db.timeline_files(main.id).unwrap();
    let disks = (disk(&checkout.root), disk(&agent.root));

    let compacted = env.db.compact_tree(main.tree_id).unwrap();

    assert_eq!(
        compacted,
        trama_core::Tree {
            epoch: 1,
            ..before.clone()
        }
    );
    assert_eq!(env.db.tree(main.tree_id).unwrap(), compacted);
    assert_eq!(
        env.db.timelines(main.tree_id).unwrap(),
        [main.clone(), fork.clone()]
    );
    assert!(matches!(
        env.db.timeline_files(behind.id),
        Err(DbError::NotFound { .. })
    ));
    assert_eq!(env.db.timeline_files(main.id).unwrap(), files);
    assert_eq!(env.db.timeline_files(fork.id).unwrap(), files);
    assert_eq!((disk(&checkout.root), disk(&agent.root)), disks);
}

#[test]
fn compacting_an_unavailable_tree_returns_the_reason_and_records_nothing() {
    let (mut env, main) = synced();
    let fork = env.db.fork_timeline(main.id).unwrap();
    write(&env.opened.checkout.root, "a.txt", "um, editado\n");
    env.db.sync_checkout(env.opened.checkout.id).unwrap();
    let before = env.db.tree(main.tree_id).unwrap();
    let reason = CompactUnavailable::Diverged {
        tree: main.tree_id,
        reference: main.id,
        diverged: vec![fork.id],
    };

    assert!(matches!(
        env.db.compact_tree(main.tree_id),
        Err(DbError::CompactUnavailable(found)) if found == reason
    ));
    assert_eq!(env.db.tree(main.tree_id).unwrap(), before);
    assert_eq!(env.db.timelines(main.tree_id).unwrap(), [main, fork]);
}

#[test]
fn after_compacting_the_checkouts_keep_syncing_and_the_epoch_survives_reopening() {
    let (mut env, main) = synced();
    let checkout = env.opened.checkout.clone();
    let fork = env.db.fork_timeline(main.id).unwrap();
    let agent = env
        .db
        .mount_timeline(fork.id, &path(&env, "agente"))
        .unwrap();
    env.db.compact_tree(main.tree_id).unwrap();

    write(&checkout.root, "a.txt", "um, depois da compactação\n");
    write(&agent.root, "novo.txt", "novo\n");
    env.db.sync_checkout(checkout.id).unwrap();
    env.db.sync_checkout(agent.id).unwrap();
    env.reopen();

    assert_eq!(env.db.tree(main.tree_id).unwrap().epoch, 1);
    let texts = |timeline| {
        env.db
            .timeline_files(timeline)
            .unwrap()
            .into_iter()
            .filter_map(|file| match file.content {
                trama_db::FileContent::Text(text) => {
                    Some((file.path.to_str().unwrap().to_owned(), text))
                }
                _ => None,
            })
            .filter(|(path, _)| !path.starts_with(".trama"))
            .collect::<Vec<_>>()
    };
    let text = |path: &str, body: &str| (path.to_owned(), body.to_owned());
    assert_eq!(
        texts(main.id),
        [
            text("a.txt", "um, depois da compactação\n"),
            text("src/lib.rs", "// lib\n")
        ]
    );
    assert_eq!(
        texts(fork.id),
        [
            text("a.txt", "um\n"),
            text("novo.txt", "novo\n"),
            text("src/lib.rs", "// lib\n")
        ]
    );
}
