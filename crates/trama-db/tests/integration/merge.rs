//! Merge de linha do tempo: uma linha do tempo mesclada em outra da mesma árvore, com o disco dos
//! checkouts que montam as duas importado antes e o resultado escrito no checkout de destino.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use trama_core::Timeline;
use trama_db::{DbError, FileContent, MergeAvailability, MergeUnavailable, TimelineFile};

fn write(root: &Path, relative: &str, body: impl AsRef<[u8]>) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// O caminho canônico de `name` dentro do diretório temporário do teste, sem criar nada.
fn path(env: &common::Env, name: &str) -> PathBuf {
    fs::canonicalize(env.dir.path()).unwrap().join(name)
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

/// O workspace de `common::env`, com `a.txt` e `src/lib.rs` sincronizados na linha do tempo
/// principal.
fn synced() -> (common::Env, Timeline) {
    let mut env = common::env();
    let root = env.opened.checkout.root.clone();
    write(&root, "a.txt", "um\ndois\ntrês\n");
    write(&root, "src/lib.rs", "// lib\n");
    let main = env
        .db
        .sync_checkout(env.opened.checkout.id)
        .unwrap()
        .timeline;
    (env, main)
}

#[test]
fn merging_a_timeline_into_itself_or_into_one_of_another_tree_is_unavailable_and_says_why() {
    let (mut env, main) = synced();
    let fork = env.db.fork_timeline(main.id).unwrap();
    let other = env
        .db
        .open_workspace(&path(&env, "outro"))
        .unwrap()
        .checkout;
    let other = env.db.sync_checkout(other.id).unwrap().timeline;

    assert_eq!(
        env.db.merge_availability(fork.id, main.id).unwrap(),
        MergeAvailability::Available
    );
    assert_eq!(
        env.db.merge_availability(fork.id, fork.id).unwrap(),
        MergeAvailability::Unavailable(MergeUnavailable::SameTimeline { timeline: fork.id })
    );
    assert_eq!(
        env.db.merge_availability(fork.id, other.id).unwrap(),
        MergeAvailability::Unavailable(MergeUnavailable::DifferentTrees {
            source_tree: main.tree_id,
            target_tree: other.tree_id,
        })
    );
}

#[test]
fn merging_where_it_is_unavailable_records_nothing_and_gives_the_same_reason() {
    let (mut env, main) = synced();
    let root = env.opened.checkout.root.clone();
    let other = env
        .db
        .open_workspace(&path(&env, "outro"))
        .unwrap()
        .checkout;
    let other = env.db.sync_checkout(other.id).unwrap().timeline;
    let before = env.db.timeline_files(main.id).unwrap();
    let other_before = env.db.timeline_files(other.id).unwrap();
    // Uma edição pendente no disco: o merge recusado não a importa.
    write(&root, "a.txt", "pendente\n");

    for (source, target) in [(main.id, main.id), (other.id, main.id)] {
        let MergeAvailability::Unavailable(reason) =
            env.db.merge_availability(source, target).unwrap()
        else {
            panic!("o merge de {source} em {target} está disponível");
        };

        let error = env.db.merge_timeline(source, target).unwrap_err();

        assert!(
            matches!(&error, DbError::MergeUnavailable(refused) if *refused == reason),
            "{error:?}"
        );
        assert_eq!(env.db.timeline_files(main.id).unwrap(), before);
        assert_eq!(
            fs::read_to_string(root.join("a.txt")).unwrap(),
            "pendente\n"
        );
    }
    assert_eq!(env.db.timeline_files(other.id).unwrap(), other_before);
}

/// O workspace sincronizado, com a linha do tempo principal montada no checkout dele e um fork
/// montado no diretório `agente`.
fn with_agent() -> (common::Env, Timeline, Timeline, trama_core::Checkout) {
    let (mut env, main) = synced();
    let fork = env.db.fork_timeline(main.id).unwrap();
    let agent = env
        .db
        .mount_timeline(fork.id, &path(&env, "agente"))
        .unwrap();
    (env, main, fork, agent)
}

#[test]
fn the_merge_writes_the_result_in_the_checkout_that_mounts_the_target_right_away() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");
    write(&agent.root, "src/novo.rs", "// novo\n");
    env.db.sync_checkout(agent.id).unwrap();

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(merged.timeline, main);
    assert_eq!(merged.warnings, []);
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "um\ndois\ntrês, do agente\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("src/novo.rs")).unwrap(),
        "// novo\n"
    );
    assert_eq!(
        env.db.timeline_files(main.id).unwrap(),
        env.db.timeline_files(fork.id).unwrap()
    );
    // O disco já é a linha do tempo: o sync seguinte não traz nada.
    let files = env.db.timeline_files(main.id).unwrap();
    env.db.sync_checkout(env.opened.checkout.id).unwrap();
    assert_eq!(env.db.timeline_files(main.id).unwrap(), files);
}

#[test]
fn the_merge_first_imports_the_pending_disk_edits_of_both_checkouts_and_joins_concurrent_text() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    // Nada disso passou por um sync.
    write(&root, "a.txt", "um, na origem\ndois\ntrês\n");
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");
    write(&agent.root, "src/novo.rs", "// novo\n");

    env.db.merge_timeline(fork.id, main.id).unwrap();

    let joined = "um, na origem\ndois\ntrês, do agente\n";
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), joined);
    assert_eq!(
        texts(&env.db.timeline_files(main.id).unwrap()),
        [
            (".trama/.gitignore", Some("checkout.local.json\n")),
            ("a.txt", Some(joined)),
            ("src/lib.rs", Some("// lib\n")),
            ("src/novo.rs", Some("// novo\n")),
        ]
    );
    // A origem do merge recebeu só o disco do agente.
    assert_eq!(
        texts(&env.db.timeline_files(fork.id).unwrap()),
        [
            (".trama/.gitignore", Some("checkout.local.json\n")),
            ("a.txt", Some("um\ndois\ntrês, do agente\n")),
            ("src/lib.rs", Some("// lib\n")),
            ("src/novo.rs", Some("// novo\n")),
        ]
    );
    assert_eq!(
        fs::read_to_string(agent.root.join("a.txt")).unwrap(),
        "um\ndois\ntrês, do agente\n"
    );
}

/// Os arquivos e links abaixo de `root`, por caminho relativo, sem seguir links e sem o marcador.
fn disk_paths(root: &Path) -> Vec<String> {
    fn visit(root: &Path, dir: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                found.push(format!("{}/", path.strip_prefix(root).unwrap().display()));
                visit(root, &path, found);
            } else {
                let relative = path.strip_prefix(root).unwrap();
                found.push(relative.to_str().unwrap().to_owned());
            }
        }
    }
    let mut found = Vec::new();
    visit(root, root, &mut found);
    found.retain(|path| !path.starts_with(".trama/checkout.local.json"));
    found.sort();
    found
}

#[test]
fn the_merge_deletes_from_the_target_checkout_what_left_the_timeline_and_follows_renames() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    let before = env.db.timeline_files(main.id).unwrap();
    fs::create_dir(agent.root.join("docs")).unwrap();
    fs::rename(agent.root.join("a.txt"), agent.root.join("docs/a.txt")).unwrap();
    fs::remove_file(agent.root.join("src/lib.rs")).unwrap();

    env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(
        disk_paths(&root),
        [".trama/", ".trama/.gitignore", "docs/", "docs/a.txt"]
    );
    let after = env.db.timeline_files(main.id).unwrap();
    assert_eq!(
        texts(&after),
        [
            (".trama/.gitignore", Some("checkout.local.json\n")),
            ("docs/a.txt", Some("um\ndois\ntrês\n")),
        ]
    );
    let id = |files: &[TimelineFile], path: &str| {
        files
            .iter()
            .find(|file| file.path == Path::new(path))
            .unwrap()
            .id
    };
    assert_eq!(id(&after, "docs/a.txt"), id(&before, "a.txt"));
    env.db.sync_checkout(env.opened.checkout.id).unwrap();
    assert_eq!(env.db.timeline_files(main.id).unwrap(), after);
}

#[cfg(unix)]
#[test]
fn in_a_target_checkout_without_write_permission_the_result_waits_in_the_timeline_until_a_sync() {
    use std::os::unix::fs::PermissionsExt;
    use trama_db::{MergeWarning, SyncWarning};

    let (mut env, main, fork, agent) = with_agent();
    let origin = env.opened.checkout.clone();
    let lock = |mode: u32| {
        fs::set_permissions(&origin.root, fs::Permissions::from_mode(mode)).unwrap();
    };
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");

    lock(0o555);
    let merged = env.db.merge_timeline(fork.id, main.id);
    // A pasta não aceita arquivo novo, mas o arquivo que já existe aceita edição da pessoa.
    write(&origin.root, "a.txt", "um, na origem\ndois\ntrês\n");
    let read_only = env.db.sync_checkout(origin.id);
    lock(0o755);
    let (merged, read_only) = (merged.unwrap(), read_only.unwrap());

    assert!(
        matches!(
            merged.warnings.as_slice(),
            [MergeWarning::NotWritable { checkout, reason }]
                if *checkout == origin.id && !reason.is_empty()
        ),
        "{:?}",
        merged.warnings
    );
    assert!(matches!(
        read_only.warnings.as_slice(),
        [SyncWarning::NotWritable { .. }]
    ));
    // A edição feita no disco depois do merge entra sem desfazer o que veio do agente.
    let joined = "um, na origem\ndois\ntrês, do agente\n";
    let files = env.db.timeline_files(main.id).unwrap();
    assert_eq!(
        texts(&files).into_iter().find(|(path, _)| *path == "a.txt"),
        Some(("a.txt", Some(joined)))
    );
    assert_eq!(
        fs::read_to_string(origin.root.join("a.txt")).unwrap(),
        "um, na origem\ndois\ntrês\n"
    );

    let writable = env.db.sync_checkout(origin.id).unwrap();

    assert_eq!(writable.warnings, []);
    assert_eq!(
        fs::read_to_string(origin.root.join("a.txt")).unwrap(),
        joined
    );
    assert_eq!(env.db.timeline_files(main.id).unwrap(), files);
}

/// Escreve o arquivo com o mtime `at`, como se ele não tivesse mudado desde então.
fn write_at(root: &Path, relative: &str, body: &str, at: std::time::SystemTime) {
    write(root, relative, body);
    fs::File::options()
        .write(true)
        .open(root.join(relative))
        .unwrap()
        .set_modified(at)
        .unwrap();
}

#[test]
fn the_merge_never_overwrites_a_file_changed_since_the_last_sync_which_waits_for_the_next_one() {
    use trama_db::{MergeWarning, PostponeReason};

    let mut env = common::env();
    let origin = env.opened.checkout.clone();
    // Um mtime antigo vale como prova, no índice, de que o arquivo não mudou.
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    write_at(&origin.root, "a.txt", "um\ndois\ntrês\n", old);
    let main = env.db.sync_checkout(origin.id).unwrap().timeline;
    let fork = env.db.fork_timeline(main.id).unwrap();
    let agent = env
        .db
        .mount_timeline(fork.id, &path(&env, "agente"))
        .unwrap();
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");
    // Mesmo tamanho e mesmo mtime: a importação não vê esta edição.
    write_at(&origin.root, "a.txt", "UM\ndois\ntrês\n", old);

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(
        merged.warnings,
        [MergeWarning::Postponed {
            checkout: origin.id,
            path: PathBuf::from("a.txt"),
            reason: PostponeReason::Changed,
        }]
    );
    assert_eq!(
        fs::read_to_string(origin.root.join("a.txt")).unwrap(),
        "UM\ndois\ntrês\n"
    );

    let synced = env.db.sync_checkout(origin.id).unwrap();

    assert_eq!(synced.warnings, []);
    let joined = "UM\ndois\ntrês, do agente\n";
    assert_eq!(
        fs::read_to_string(origin.root.join("a.txt")).unwrap(),
        joined
    );
    assert_eq!(
        texts(&env.db.timeline_files(main.id).unwrap())
            .into_iter()
            .find(|(path, _)| *path == "a.txt"),
        Some(("a.txt", Some(joined)))
    );
}

#[test]
fn the_merge_never_overwrites_a_file_the_target_never_imported_such_as_an_ignored_one() {
    use trama_db::{MergeWarning, PostponeReason};

    let mut env = common::env();
    let origin = env.opened.checkout.clone();
    write(&origin.root, ".gitignore", "*.log\n");
    write(&origin.root, "debug.log", "log da pessoa\n");
    let main = env.db.sync_checkout(origin.id).unwrap().timeline;
    let fork = env.db.fork_timeline(main.id).unwrap();
    let agent = env
        .db
        .mount_timeline(fork.id, &path(&env, "agente"))
        .unwrap();
    // O agente deixa de ignorar os logs e cria um no mesmo caminho.
    write(&agent.root, ".gitignore", "");
    write(&agent.root, "debug.log", "log do agente\n");

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(
        merged.warnings,
        [MergeWarning::Postponed {
            checkout: origin.id,
            path: PathBuf::from("debug.log"),
            reason: PostponeReason::Occupied,
        }]
    );
    assert_eq!(
        fs::read_to_string(origin.root.join("debug.log")).unwrap(),
        "log da pessoa\n"
    );
    assert_eq!(
        fs::read_to_string(origin.root.join(".gitignore")).unwrap(),
        ""
    );
}

#[test]
fn a_new_file_the_merge_postponed_is_written_by_the_next_sync_once_its_path_is_free() {
    use trama_db::{MergeWarning, PostponeReason};

    let mut env = common::env();
    let origin = env.opened.checkout.clone();
    write(&origin.root, ".gitignore", "*.log\n");
    write(&origin.root, "debug.log", "log da pessoa\n");
    let main = env.db.sync_checkout(origin.id).unwrap().timeline;
    let fork = env.db.fork_timeline(main.id).unwrap();
    let agent = env
        .db
        .mount_timeline(fork.id, &path(&env, "agente"))
        .unwrap();
    write(&agent.root, ".gitignore", "");
    write(&agent.root, "debug.log", "log do agente\n");
    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();
    assert!(matches!(
        merged.warnings.as_slice(),
        [MergeWarning::Postponed {
            reason: PostponeReason::Occupied,
            ..
        }]
    ));

    // A pessoa tira o log dela do caminho; nada mudou na linha do tempo nem no que ela importa.
    fs::remove_file(origin.root.join("debug.log")).unwrap();
    let synced = env.db.sync_checkout(origin.id).unwrap();

    assert!(synced.warnings.is_empty(), "{:?}", synced.warnings);
    assert_eq!(
        fs::read_to_string(origin.root.join("debug.log")).unwrap(),
        "log do agente\n"
    );
}

#[cfg(unix)]
#[test]
fn a_file_the_merge_cannot_write_waits_for_the_next_sync_without_stopping_the_others() {
    use std::os::unix::fs::PermissionsExt;
    use trama_db::{MergeWarning, PostponeReason};

    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    let lock = |mode: u32| {
        fs::set_permissions(root.join("src"), fs::Permissions::from_mode(mode)).unwrap();
    };
    fs::rename(agent.root.join("a.txt"), agent.root.join("src/a.txt")).unwrap();
    write(&agent.root, "b.txt", "b\n");

    lock(0o555);
    let merged = env.db.merge_timeline(fork.id, main.id);
    lock(0o755);
    let merged = merged.unwrap();

    assert!(
        matches!(
            merged.warnings.as_slice(),
            [MergeWarning::Postponed { checkout, path, reason: PostponeReason::Failed(reason) }]
                if *checkout == env.opened.checkout.id
                    && *path == Path::new("src/a.txt")
                    && !reason.is_empty()
        ),
        "{:?}",
        merged.warnings
    );
    // O arquivo só sai do caminho antigo quando chega no novo.
    assert_eq!(
        disk_paths(&root),
        [
            ".trama/",
            ".trama/.gitignore",
            "a.txt",
            "b.txt",
            "src/",
            "src/lib.rs"
        ]
    );

    let synced = env.db.sync_checkout(env.opened.checkout.id).unwrap();

    assert_eq!(synced.warnings, []);
    assert_eq!(
        disk_paths(&root),
        [
            ".trama/",
            ".trama/.gitignore",
            "b.txt",
            "src/",
            "src/a.txt",
            "src/lib.rs"
        ]
    );
    assert_eq!(
        env.db.timeline_files(main.id).unwrap(),
        env.db.timeline_files(fork.id).unwrap()
    );
}

#[test]
fn the_source_timeline_stays_alive_and_editable_after_the_merge() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");
    env.db.merge_timeline(fork.id, main.id).unwrap();
    let merged = env.db.timeline_files(main.id).unwrap();

    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente de novo\n");
    let synced = env.db.sync_checkout(agent.id).unwrap();

    assert_eq!(synced.timeline, fork);
    assert_eq!(
        env.db.mounted_timeline(agent.id).unwrap(),
        Some(fork.clone())
    );
    assert_eq!(env.db.timeline_files(main.id).unwrap(), merged);
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "um\ndois\ntrês, do agente\n"
    );
    // Um merge seguinte traz só o que mudou na origem desde o anterior.
    write(&root, "a.txt", "um, na origem\ndois\ntrês, do agente\n");
    env.db.merge_timeline(fork.id, main.id).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "um, na origem\ndois\ntrês, do agente de novo\n"
    );
}

#[test]
fn a_checkout_whose_directory_is_gone_does_not_block_the_merge_and_is_reported() {
    use trama_db::MergeWarning;

    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");
    env.db.sync_checkout(agent.id).unwrap();
    fs::remove_dir_all(&agent.root).unwrap();

    let into_main = env.db.merge_timeline(fork.id, main.id).unwrap();
    write(&root, "a.txt", "um, na origem\ndois\ntrês, do agente\n");
    let into_fork = env.db.merge_timeline(main.id, fork.id).unwrap();

    let unavailable = [MergeWarning::CheckoutUnavailable { checkout: agent.id }];
    assert_eq!(into_main.warnings, unavailable);
    assert_eq!(into_fork.warnings, unavailable);
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "um, na origem\ndois\ntrês, do agente\n"
    );
    assert_eq!(
        env.db.timeline_files(fork.id).unwrap(),
        env.db.timeline_files(main.id).unwrap()
    );
    assert!(!agent.root.exists());
}

#[cfg(unix)]
#[test]
fn the_tree_waits_to_compact_while_a_checkout_disk_waits_for_a_merge_and_merges_after_compacting() {
    use std::os::unix::fs::PermissionsExt;
    use trama_db::{CompactAvailability, CompactUnavailable};

    let (mut env, main, fork, agent) = with_agent();
    let origin = env.opened.checkout.clone();
    let lock = |mode: u32| {
        fs::set_permissions(&origin.root, fs::Permissions::from_mode(mode)).unwrap();
    };
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");
    lock(0o555);
    let merged = env.db.merge_timeline(fork.id, main.id);
    lock(0o755);
    merged.unwrap();

    // As duas linhas do tempo estão no mesmo estado, mas o disco da origem ainda não.
    let waiting = CompactUnavailable::DiskBehind {
        tree: main.tree_id,
        checkout: origin.id,
    };
    assert_eq!(
        env.db.compact_availability(main.tree_id).unwrap(),
        CompactAvailability::Unavailable(waiting.clone())
    );
    let error = env.db.compact_tree(main.tree_id).unwrap_err();
    assert!(
        matches!(&error, DbError::CompactUnavailable(refused) if *refused == waiting),
        "{error:?}"
    );

    env.db.sync_checkout(origin.id).unwrap();
    assert_eq!(
        env.db.compact_availability(main.tree_id).unwrap(),
        CompactAvailability::Available
    );
    env.db.compact_tree(main.tree_id).unwrap();

    write(
        &origin.root,
        "a.txt",
        "um, na origem\ndois\ntrês, do agente\n",
    );
    write(
        &agent.root,
        "a.txt",
        "um\ndois\ntrês, do agente, compactado\n",
    );
    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(merged.warnings, []);
    assert_eq!(
        fs::read_to_string(origin.root.join("a.txt")).unwrap(),
        "um, na origem\ndois\ntrês, do agente, compactado\n"
    );
}

/// Os arquivos e links abaixo de `root`, como em [`disk_paths`], com os bytes de cada um.
fn disk(root: &Path) -> Vec<(String, Vec<u8>)> {
    disk_paths(root)
        .into_iter()
        .filter(|path| !path.ends_with('/'))
        .map(|path| {
            let bytes = fs::read(root.join(&path)).unwrap();
            (path, bytes)
        })
        .collect()
}

/// O id do arquivo em `path` na linha do tempo.
fn file_id(env: &common::Env, timeline: &Timeline, path: &str) -> trama_core::FileId {
    env.db
        .timeline_files(timeline.id)
        .unwrap()
        .into_iter()
        .find(|file| file.path == Path::new(path))
        .unwrap()
        .id
}

#[test]
fn two_files_created_at_the_same_path_both_stay_on_disk_and_the_larger_id_gets_the_suffix() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&root, "notas.txt", "da pessoa\n");
    write(&agent.root, "notas.txt", "do agente\n");
    env.db.sync_checkout(env.opened.checkout.id).unwrap();
    env.db.sync_checkout(agent.id).unwrap();
    let mine = (file_id(&env, &main, "notas.txt"), "da pessoa\n");
    let theirs = (file_id(&env, &fork, "notas.txt"), "do agente\n");
    let (kept, suffixed) = if mine.0 < theirs.0 {
        (mine, theirs)
    } else {
        (theirs, mine)
    };
    let suffixed_path = format!("notas (conflito {}).txt", &suffixed.0.to_string()[..8]);

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(merged.warnings, []);
    assert_eq!(fs::read_to_string(root.join("notas.txt")).unwrap(), kept.1);
    assert_eq!(
        fs::read_to_string(root.join(&suffixed_path)).unwrap(),
        suffixed.1
    );
    assert_eq!(file_id(&env, &main, "notas.txt"), kept.0);
    assert_eq!(file_id(&env, &main, &suffixed_path), suffixed.0);
    // O disco já é a linha do tempo: o sync seguinte não traz nada.
    let files = env.db.timeline_files(main.id).unwrap();
    let synced = env.db.sync_checkout(env.opened.checkout.id).unwrap();
    assert_eq!(synced.warnings, []);
    assert_eq!(env.db.timeline_files(main.id).unwrap(), files);
    // O merge no sentido oposto chega ao mesmo disco.
    env.db.merge_timeline(main.id, fork.id).unwrap();
    assert_eq!(disk(&agent.root), disk(&root));
}

#[test]
fn two_files_whose_paths_differ_only_in_case_both_stay_on_disk_and_the_larger_id_gets_the_suffix() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&root, "Notas.txt", "da pessoa\n");
    write(&agent.root, "notas.txt", "do agente\n");
    env.db.sync_checkout(env.opened.checkout.id).unwrap();
    env.db.sync_checkout(agent.id).unwrap();
    let mine = (file_id(&env, &main, "Notas.txt"), "Notas", "da pessoa\n");
    let theirs = (file_id(&env, &fork, "notas.txt"), "notas", "do agente\n");
    let (kept, suffixed) = if mine.0 < theirs.0 {
        (mine, theirs)
    } else {
        (theirs, mine)
    };
    let kept_path = format!("{}.txt", kept.1);
    let suffixed_path = format!(
        "{} (conflito {}).txt",
        suffixed.1,
        &suffixed.0.to_string()[..8]
    );

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(merged.warnings, []);
    let mut expected = vec![kept_path.clone(), suffixed_path.clone()];
    expected.sort();
    let on_disk: Vec<String> = disk_paths(&root)
        .into_iter()
        .filter(|path| path.to_lowercase().starts_with("notas"))
        .collect();
    assert_eq!(on_disk, expected);
    assert_eq!(fs::read_to_string(root.join(&kept_path)).unwrap(), kept.2);
    assert_eq!(
        fs::read_to_string(root.join(&suffixed_path)).unwrap(),
        suffixed.2
    );
    assert_eq!(file_id(&env, &main, &kept_path), kept.0);
    assert_eq!(file_id(&env, &main, &suffixed_path), suffixed.0);
    // O disco já é a linha do tempo: o sync seguinte não traz nada.
    let files = env.db.timeline_files(main.id).unwrap();
    let synced = env.db.sync_checkout(env.opened.checkout.id).unwrap();
    assert_eq!(synced.warnings, []);
    assert_eq!(env.db.timeline_files(main.id).unwrap(), files);
    // O merge no sentido oposto chega ao mesmo disco.
    let merged = env.db.merge_timeline(main.id, fork.id).unwrap();
    assert_eq!(merged.warnings, []);
    assert_eq!(disk(&agent.root), disk(&root));
}

/// Os caminhos de `disk_paths` que ficam na pasta `docs`, com qualquer grafia.
fn docs_on_disk(root: &Path) -> Vec<String> {
    disk_paths(root)
        .into_iter()
        .filter(|path| path.to_lowercase().starts_with("docs/"))
        .collect()
}

#[test]
fn folders_that_differ_only_in_case_end_as_one_on_both_disks_and_the_next_sync_changes_nothing() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&root, "Docs/x.md", "da pessoa\n");
    write(&agent.root, "docs/y.md", "do agente\n");
    env.db.sync_checkout(env.opened.checkout.id).unwrap();
    env.db.sync_checkout(agent.id).unwrap();
    let mine = file_id(&env, &main, "Docs/x.md");
    let theirs = file_id(&env, &fork, "docs/y.md");
    // A pasta fica com a grafia do arquivo de menor id: um dos dois discos troca a grafia dela.
    let folder = if mine < theirs { "Docs" } else { "docs" };
    let (x, y) = (format!("{folder}/x.md"), format!("{folder}/y.md"));

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(merged.warnings, []);
    assert_eq!(
        docs_on_disk(&root),
        [format!("{folder}/"), x.clone(), y.clone()]
    );
    assert_eq!(fs::read_to_string(root.join(&x)).unwrap(), "da pessoa\n");
    assert_eq!(fs::read_to_string(root.join(&y)).unwrap(), "do agente\n");
    assert_eq!(file_id(&env, &main, &x), mine);
    assert_eq!(file_id(&env, &main, &y), theirs);
    // O disco já é a linha do tempo: o sync seguinte não grava mudança nem adia arquivo.
    let files = env.db.timeline_files(main.id).unwrap();
    let heads = env.db.tree_heads(main.tree_id).unwrap();
    let synced = env.db.sync_checkout(env.opened.checkout.id).unwrap();
    assert_eq!(synced.warnings, []);
    assert_eq!(env.db.tree_heads(main.tree_id).unwrap(), heads);
    // O merge no sentido oposto chega ao mesmo disco, e o sync seguinte do agente também.
    let merged = env.db.merge_timeline(main.id, fork.id).unwrap();
    assert_eq!(merged.warnings, []);
    assert_eq!(disk(&agent.root), disk(&root));
    let heads = env.db.tree_heads(main.tree_id).unwrap();
    let synced = env.db.sync_checkout(agent.id).unwrap();
    assert_eq!(synced.warnings, []);
    assert_eq!(env.db.tree_heads(main.tree_id).unwrap(), heads);
    assert_eq!(env.db.timeline_files(fork.id).unwrap(), files);
    assert_eq!(env.db.timeline_files(main.id).unwrap(), files);
}

#[test]
fn a_file_renamed_only_in_case_in_the_other_timeline_is_renamed_in_place_on_disk() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    let id = file_id(&env, &main, "a.txt");
    fs::rename(agent.root.join("a.txt"), agent.root.join("A.txt")).unwrap();
    env.db.sync_checkout(agent.id).unwrap();

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(merged.warnings, []);
    assert_eq!(file_id(&env, &main, "A.txt"), id);
    assert_eq!(disk(&root), disk(&agent.root));
    let heads = env.db.tree_heads(main.tree_id).unwrap();
    let synced = env.db.sync_checkout(env.opened.checkout.id).unwrap();
    assert_eq!(synced.warnings, []);
    assert_eq!(env.db.tree_heads(main.tree_id).unwrap(), heads);
}

#[test]
fn a_joined_folder_renamed_only_in_case_on_disk_reaches_the_tree() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&root, "Docs/x.md", "da pessoa\n");
    write(&agent.root, "docs/y.md", "do agente\n");
    env.db.sync_checkout(env.opened.checkout.id).unwrap();
    env.db.sync_checkout(agent.id).unwrap();
    env.db.merge_timeline(fork.id, main.id).unwrap();
    let folder = docs_on_disk(&root).remove(0);

    fs::rename(root.join(folder), root.join("DOCS")).unwrap();
    let synced = env.db.sync_checkout(env.opened.checkout.id).unwrap();

    assert_eq!(synced.warnings, []);
    let paths: Vec<String> = env
        .db
        .timeline_files(main.id)
        .unwrap()
        .into_iter()
        .map(|file| file.path.to_str().unwrap().to_owned())
        .filter(|path| path.to_lowercase().starts_with("docs/"))
        .collect();
    assert_eq!(paths, ["DOCS/x.md", "DOCS/y.md"]);
    assert_eq!(docs_on_disk(&root), ["DOCS/", "DOCS/x.md", "DOCS/y.md"]);
    let heads = env.db.tree_heads(main.tree_id).unwrap();
    let synced = env.db.sync_checkout(env.opened.checkout.id).unwrap();
    assert_eq!(synced.warnings, []);
    assert_eq!(env.db.tree_heads(main.tree_id).unwrap(), heads);
}

#[test]
fn an_edit_in_the_file_with_the_suffix_goes_into_that_file_and_a_rename_ends_the_conflict() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&root, "notas.txt", "da pessoa\n");
    write(&agent.root, "notas.txt", "do agente\n");
    env.db.merge_timeline(fork.id, main.id).unwrap();
    let suffixed = disk_paths(&root)
        .into_iter()
        .find(|path| path.starts_with("notas (conflito "))
        .unwrap();
    let id = file_id(&env, &main, &suffixed);

    write(&root, &suffixed, "editado com sufixo\n");
    env.db.sync_checkout(env.opened.checkout.id).unwrap();

    let files = env.db.timeline_files(main.id).unwrap();
    let edited = files.iter().find(|file| file.id == id).unwrap();
    assert_eq!(edited.path, Path::new(&suffixed));
    assert_eq!(
        edited.content,
        FileContent::Text("editado com sufixo\n".to_owned())
    );

    fs::rename(root.join(&suffixed), root.join("outras notas.txt")).unwrap();
    env.db.sync_checkout(env.opened.checkout.id).unwrap();

    assert_eq!(file_id(&env, &main, "outras notas.txt"), id);
    assert_eq!(
        disk_paths(&root),
        [
            ".trama/",
            ".trama/.gitignore",
            "a.txt",
            "notas.txt",
            "outras notas.txt",
            "src/",
            "src/lib.rs"
        ]
    );
}

#[test]
fn an_edit_wins_over_a_concurrent_deletion_of_the_same_file_in_the_merge() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    fs::remove_file(root.join("a.txt")).unwrap();
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");

    env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "um\ndois\ntrês, do agente\n"
    );
    env.db.merge_timeline(main.id, fork.id).unwrap();
    assert_eq!(disk(&agent.root), disk(&root));
}

#[test]
fn concurrent_renames_of_the_same_file_end_at_one_path_on_both_disks() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    fs::rename(root.join("a.txt"), root.join("b.txt")).unwrap();
    fs::rename(agent.root.join("a.txt"), agent.root.join("c.txt")).unwrap();

    env.db.merge_timeline(fork.id, main.id).unwrap();
    env.db.merge_timeline(main.id, fork.id).unwrap();

    let renamed: Vec<String> = disk_paths(&root)
        .into_iter()
        .filter(|path| ["a.txt", "b.txt", "c.txt"].contains(&path.as_str()))
        .collect();
    assert!(renamed == ["b.txt"] || renamed == ["c.txt"], "{renamed:?}");
    assert_eq!(
        fs::read_to_string(root.join(&renamed[0])).unwrap(),
        "um\ndois\ntrês\n"
    );
    assert_eq!(disk(&agent.root), disk(&root));
}

#[test]
fn a_rename_concurrent_with_an_edit_ends_on_disk_renamed_and_edited() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    fs::create_dir(root.join("docs")).unwrap();
    fs::rename(root.join("a.txt"), root.join("docs/a.txt")).unwrap();
    write(&agent.root, "a.txt", "um\ndois\ntrês, do agente\n");

    env.db.merge_timeline(fork.id, main.id).unwrap();

    assert_eq!(
        disk_paths(&root),
        [
            ".trama/",
            ".trama/.gitignore",
            "docs/",
            "docs/a.txt",
            "src/",
            "src/lib.rs"
        ]
    );
    assert_eq!(
        fs::read_to_string(root.join("docs/a.txt")).unwrap(),
        "um\ndois\ntrês, do agente\n"
    );
    env.db.merge_timeline(main.id, fork.id).unwrap();
    assert_eq!(disk(&agent.root), disk(&root));
}

#[test]
fn concurrent_edits_of_a_binary_end_with_the_same_winner_on_both_disks() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&root, "imagem.bin", [0xff, 0x00]);
    env.db.merge_timeline(main.id, fork.id).unwrap();
    write(&root, "imagem.bin", [0xff, 0x01]);
    write(&agent.root, "imagem.bin", [0xff, 0x02]);

    env.db.merge_timeline(fork.id, main.id).unwrap();
    env.db.merge_timeline(main.id, fork.id).unwrap();

    let winner = fs::read(root.join("imagem.bin")).unwrap();
    assert!(
        winner == [0xff, 0x01] || winner == [0xff, 0x02],
        "{winner:?}"
    );
    assert_eq!(disk(&agent.root), disk(&root));
}

#[test]
fn after_compacting_both_files_of_a_path_collision_stay_where_they_are_on_disk() {
    let (mut env, main, fork, agent) = with_agent();
    let root = env.opened.checkout.root.clone();
    write(&root, "notas.txt", "da pessoa\n");
    write(&agent.root, "notas.txt", "do agente\n");
    env.db.merge_timeline(fork.id, main.id).unwrap();
    env.db.merge_timeline(main.id, fork.id).unwrap();
    let files = env.db.timeline_files(main.id).unwrap();
    let before = disk(&root);

    env.db.compact_tree(main.tree_id).unwrap();
    let synced = env.db.sync_checkout(env.opened.checkout.id).unwrap();

    assert_eq!(synced.warnings, []);
    assert_eq!(env.db.timeline_files(main.id).unwrap(), files);
    assert_eq!(disk(&root), before);
    assert_eq!(disk(&agent.root), before);
}
