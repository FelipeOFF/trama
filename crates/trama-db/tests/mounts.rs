//! Fork e montagem de linha do tempo: uma linha do tempo nova a partir de outra, montada num
//! diretório novo, que vira outro checkout do mesmo workspace.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use trama_core::Timeline;
use trama_db::{MountAvailability, MountUnavailable};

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
fn a_fork_is_a_new_timeline_with_the_state_of_its_origin_which_it_records() {
    let (mut env, main) = synced();

    let fork = env.db.fork_timeline(main.id).unwrap();

    assert_ne!(fork.id, main.id);
    assert_eq!(fork.tree_id, main.tree_id);
    assert_eq!(fork.origin_id, Some(main.id));
    assert!(!fork.archived);
    assert_eq!(fork.created_at, common::START);
    assert_eq!(
        env.db.timeline_files(fork.id).unwrap(),
        env.db.timeline_files(main.id).unwrap()
    );
}

#[test]
fn a_missing_or_empty_directory_serves_for_a_mount() {
    let (env, main) = synced();
    let missing = path(&env, "agentes/novo");
    let empty = path(&env, "vazio");
    fs::create_dir(&empty).unwrap();

    for dir in [missing, empty] {
        assert_eq!(
            env.db.mount_availability(main.id, &dir).unwrap(),
            MountAvailability::Available,
            "{}",
            dir.display()
        );
    }
}

#[test]
fn a_directory_with_files_does_not_serve_and_says_why() {
    let (env, main) = synced();
    let occupied = path(&env, "ocupado");
    write(&occupied, ".oculto", "");

    assert_eq!(
        env.db.mount_availability(main.id, &occupied).unwrap(),
        MountAvailability::Unavailable(MountUnavailable::NotEmpty { dir: occupied })
    );
}

#[test]
fn a_directory_equal_to_inside_or_around_another_checkout_does_not_serve_and_says_why() {
    let (mut env, main) = synced();
    let checkout = env.opened.checkout.clone();
    // Um checkout de outro workspace também conta.
    let other = env
        .db
        .open_workspace(&path(&env, "grupo/outro"))
        .unwrap()
        .checkout;
    let inside = checkout.root.join("src/novo");
    let around = path(&env, "grupo");

    let cases = [
        (
            checkout.root.clone(),
            MountUnavailable::IsCheckout {
                dir: checkout.root.clone(),
                checkout: checkout.id,
            },
        ),
        (
            inside.clone(),
            MountUnavailable::InsideCheckout {
                dir: inside,
                checkout: checkout.id,
                checkout_root: checkout.root.clone(),
            },
        ),
        (
            around.clone(),
            MountUnavailable::ContainsCheckout {
                dir: around,
                checkout: other.id,
                checkout_root: other.root.clone(),
            },
        ),
    ];
    for (dir, reason) in cases {
        assert_eq!(
            env.db.mount_availability(main.id, &dir).unwrap(),
            MountAvailability::Unavailable(reason)
        );
    }
}
