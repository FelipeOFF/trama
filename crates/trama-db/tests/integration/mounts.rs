//! Fork e montagem de linha do tempo: uma linha do tempo nova a partir de outra, montada num
//! diretório novo, que vira outro checkout do mesmo workspace.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use trama_core::{FileId, Identity, Timeline, Timestamp, Vcs};
use trama_db::{
    DbError, FileContent, MountAvailability, MountUnavailable, TimelineFile, WorkspaceAvailability,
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

/// Os arquivos e links abaixo de `root`, por caminho relativo, sem seguir links.
fn disk_paths(root: &Path) -> Vec<String> {
    fn visit(root: &Path, dir: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                visit(root, &path, found);
            } else {
                let relative = path.strip_prefix(root).unwrap();
                found.push(relative.to_str().unwrap().to_owned());
            }
        }
    }
    let mut found = Vec::new();
    visit(root, root, &mut found);
    found.sort();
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
                checkout_root: checkout.root,
            },
        ),
        (
            around.clone(),
            MountUnavailable::ContainsCheckout {
                dir: around,
                checkout: other.id,
                checkout_root: other.root,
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

#[cfg(unix)]
#[test]
fn mounting_creates_the_directory_a_new_checkout_of_the_same_workspace_and_writes_the_timeline() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let mut env = common::env();
    let origin = env.opened.checkout.clone();
    let root = origin.root.clone();
    write(&root, "README.md", "olá\n");
    write(&root, "bin/run.sh", "#!/bin/sh\n");
    fs::set_permissions(root.join("bin/run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    write(&root, "imagem.bin", [0xff, 0x00, 0x10]);
    symlink("README.md", root.join("leia")).unwrap();
    let main = env.db.sync_checkout(origin.id).unwrap().timeline;
    let fork = env.db.fork_timeline(main.id).unwrap();
    let dir = path(&env, "agentes/novo");
    env.clock.advance(1_000);

    let mounted = env.db.mount_timeline(fork.id, &dir).unwrap();

    assert_eq!(mounted.root, dir);
    assert_eq!(
        mounted.created_at,
        Timestamp::from_millis(common::START.as_millis() + 1_000)
    );
    assert_ne!(mounted.id, origin.id);
    assert_eq!(mounted.workspace_id, origin.workspace_id);
    assert_eq!(mounted.vcs, Vcs::None);
    assert_eq!(mounted.identity, Identity::Marker);
    assert_eq!(
        env.db.checkouts(origin.workspace_id).unwrap(),
        [origin.clone(), mounted.clone()]
    );
    assert_eq!(env.db.mounted_timeline(mounted.id).unwrap(), Some(fork));
    let marker = fs::read_to_string(dir.join(".trama/checkout.local.json")).unwrap();
    assert!(marker.contains("\"kind\": \"checkout\""), "{marker}");
    assert!(marker.contains(&mounted.id.to_string()), "{marker}");
    assert!(
        marker.contains(&origin.workspace_id.to_string()),
        "{marker}"
    );
    assert_eq!(
        env.db.workspace_availability(&dir).unwrap(),
        WorkspaceAvailability::Open {
            workspace: origin.workspace_id
        }
    );

    // Só os arquivos da linha do tempo e o marcador: nenhum temporário fica para trás.
    assert_eq!(
        disk_paths(&dir),
        [
            ".trama/.gitignore",
            ".trama/checkout.local.json",
            "README.md",
            "bin/run.sh",
            "imagem.bin",
            "leia"
        ]
    );
    assert_eq!(fs::read_to_string(dir.join("README.md")).unwrap(), "olá\n");
    assert_eq!(
        fs::read(dir.join("imagem.bin")).unwrap(),
        [0xff, 0x00, 0x10]
    );
    assert_eq!(
        fs::read_link(dir.join("leia")).unwrap(),
        PathBuf::from("README.md")
    );
    let mode = |path: &str| fs::metadata(dir.join(path)).unwrap().permissions().mode();
    assert_ne!(mode("bin/run.sh") & 0o111, 0);
    assert_eq!(mode("README.md") & 0o111, 0);
}

#[test]
fn mounting_where_the_directory_does_not_serve_records_nothing_and_gives_the_same_reason() {
    let (mut env, main) = synced();
    let workspace = env.opened.workspace.id;
    let root = env.opened.checkout.root.clone();
    let occupied = path(&env, "ocupado");
    write(&occupied, "x.txt", "x\n");
    let inside = root.join("src/novo");
    let checkouts = env.db.checkouts(workspace).unwrap();
    let files = env.db.timeline_files(main.id).unwrap();

    for dir in [occupied, root, inside.clone()] {
        let disk = disk_paths(&path(&env, ""));
        let MountAvailability::Unavailable(reason) =
            env.db.mount_availability(main.id, &dir).unwrap()
        else {
            panic!("{} serve para a montagem", dir.display());
        };

        let error = env.db.mount_timeline(main.id, &dir).unwrap_err();

        assert!(
            matches!(&error, DbError::MountUnavailable(refused) if *refused == reason),
            "{error:?}"
        );
        assert_eq!(disk_paths(&path(&env, "")), disk, "{}", dir.display());
    }
    assert!(!inside.exists());
    assert_eq!(env.db.checkouts(workspace).unwrap(), checkouts);
    assert_eq!(env.db.timeline_files(main.id).unwrap(), files);
}

/// Caminho e texto de cada arquivo da linha do tempo; um arquivo que não é texto sai com `None`.
fn texts(files: &[TimelineFile]) -> Vec<(&str, Option<&str>)> {
    files
        .iter()
        .map(|file| {
            let text = match &file.content {
                FileContent::Text(text) => Some(text.as_str()),
                _ => None,
            };
            (file.path.to_str().unwrap(), text)
        })
        .collect()
}

fn id_of(files: &[TimelineFile], path: &str) -> FileId {
    files
        .iter()
        .find(|file| file.path == Path::new(path))
        .unwrap_or_else(|| panic!("{path} não está na linha do tempo"))
        .id
}

#[test]
fn a_sync_in_the_mounted_directory_brings_its_edits_to_the_mounted_timeline_only() {
    let (mut env, main) = synced();
    let origin = env.opened.checkout.clone();
    let before = env.db.timeline_files(main.id).unwrap();
    let fork = env.db.fork_timeline(main.id).unwrap();
    let dir = path(&env, "agente");
    let mounted = env.db.mount_timeline(fork.id, &dir).unwrap();

    // Logo depois da montagem, o disco é a linha do tempo: o sync não traz nada.
    assert_eq!(env.db.sync_checkout(mounted.id).unwrap().timeline, fork);
    assert_eq!(env.db.timeline_files(fork.id).unwrap(), before);

    write(&dir, "a.txt", "um e dois\n");
    write(&dir, "novo.txt", "novo\n");
    fs::remove_file(dir.join("src/lib.rs")).unwrap();
    let synced = env.db.sync_checkout(mounted.id).unwrap();

    assert_eq!(synced.timeline, fork);
    let edited = env.db.timeline_files(fork.id).unwrap();
    assert_eq!(
        texts(&edited),
        [
            (".trama/.gitignore", Some("checkout.local.json\n")),
            ("a.txt", Some("um e dois\n")),
            ("novo.txt", Some("novo\n")),
        ]
    );
    assert_eq!(id_of(&edited, "a.txt"), id_of(&before, "a.txt"));
    assert_eq!(env.db.timeline_files(main.id).unwrap(), before);

    // A origem segue editável, sem levar nada para a linha do tempo montada.
    write(&origin.root, "a.txt", "um, na origem\n");
    env.db.sync_checkout(origin.id).unwrap();
    let main_files = env.db.timeline_files(main.id).unwrap();
    assert_eq!(
        texts(&main_files),
        [
            (".trama/.gitignore", Some("checkout.local.json\n")),
            ("a.txt", Some("um, na origem\n")),
            ("src/lib.rs", Some("// lib\n")),
        ]
    );
    assert_eq!(env.db.timeline_files(fork.id).unwrap(), edited);
}

#[test]
fn the_fork_and_the_mount_survive_reopening_the_database() {
    let (mut env, main) = synced();
    let workspace = env.opened.workspace.id;
    let fork = env.db.fork_timeline(main.id).unwrap();
    let dir = path(&env, "agente");
    let mounted = env.db.mount_timeline(fork.id, &dir).unwrap();
    let checkouts = env.db.checkouts(workspace).unwrap();
    let before = env.db.timeline_files(fork.id).unwrap();

    env.reopen();

    assert_eq!(env.db.checkouts(workspace).unwrap(), checkouts);
    assert_eq!(
        env.db.mounted_timeline(mounted.id).unwrap(),
        Some(fork.clone())
    );
    assert_eq!(env.db.timeline_files(fork.id).unwrap(), before);
    write(&dir, "a.txt", "um, no agente\n");
    let synced = env.db.sync_checkout(mounted.id).unwrap();
    assert_eq!(synced.timeline, fork);
    let after = env.db.timeline_files(fork.id).unwrap();
    assert_eq!(id_of(&after, "a.txt"), id_of(&before, "a.txt"));
    assert_eq!(
        texts(&after).into_iter().find(|(path, _)| *path == "a.txt"),
        Some(("a.txt", Some("um, no agente\n")))
    );
    assert_ne!(env.db.timeline_files(main.id).unwrap(), after);
}
