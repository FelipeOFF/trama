//! Fork e montagem de linha do tempo: uma linha do tempo nova a partir de outra, montada num
//! diretório novo, que vira outro checkout do mesmo workspace.

mod common;

use std::fs;
use std::path::Path;

use trama_core::Timeline;

fn write(root: &Path, relative: &str, body: impl AsRef<[u8]>) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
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
