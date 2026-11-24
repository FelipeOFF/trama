//! A base das edições externas (#128, K20 e K24): o que cada thread viu de cada arquivo, o
//! conteúdo guardado uma vez por hash e recolhido quando nada o usa, a autoria pela gravação da
//! tool, a base que sobrevive à reabertura do banco e o apagar da thread, que leva a base.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{START, env};

use std::path::Path;

use trama_core::ThreadId;
use trama_core::external::SessionId;
use trama_db::{BaseChange, BaseFile, BaseWrite, EditWriter, ExternalEditBase, GitHead};

fn file(path: &str, hash: &str, content: Option<&str>) -> BaseWrite {
    BaseWrite {
        path: path.to_owned(),
        hash: hash.to_owned(),
        size: 3,
        mtime: Some(7),
        seen: content.is_some(),
        content: content.map(|text| text.as_bytes().to_vec()),
        written: false,
    }
}

fn written(path: &str, hash: &str, content: &str) -> BaseWrite {
    BaseWrite {
        written: true,
        mtime: None,
        ..file(path, hash, Some(content))
    }
}

fn root() -> &'static Path {
    Path::new("/projeto")
}

/// A outra thread que gravou por último o `a.rs` com o hash, como o bloco a acha.
fn author(env: &crate::common::Env, thread: ThreadId, hash: &str) -> Option<EditWriter> {
    env.db
        .external_edit_authors(thread, &[(root().join("a.rs"), hash.to_owned())])
        .unwrap()
        .remove(&root().join("a.rs"))
}

#[test]
fn a_folder_without_base_has_none_and_the_first_scan_records_it() {
    let mut env = env();
    let thread = env.thread();
    assert_eq!(env.db.external_edit_base(thread.id, root()).unwrap(), None);

    let head = GitHead {
        branch: Some("main".to_owned()),
        commit: Some("abc".to_owned()),
    };
    env.db
        .save_external_edit_base(
            thread.id,
            root(),
            &BaseChange {
                head: Some(head.clone()),
                files: vec![file("a.rs", "h1", None)],
                removed: Vec::new(),
            },
        )
        .unwrap();
    env.reopen();

    let base = env
        .db
        .external_edit_base(thread.id, root())
        .unwrap()
        .unwrap();
    assert_eq!(base.head, Some(head));
    assert_eq!(
        base.files["a.rs"],
        BaseFile {
            hash: "h1".to_owned(),
            size: 3,
            mtime: Some(7),
            seen: false,
            stored: false,
        }
    );
}

#[test]
fn a_seen_file_keeps_its_content_once_per_hash_until_nothing_uses_it() {
    let mut env = env();
    let (one, two) = (env.thread(), env.thread());
    for thread in [&one, &two] {
        env.db
            .save_external_edit_base(thread.id, root(), &BaseChange::default())
            .unwrap();
        assert!(
            env.db
                .record_seen_files(thread.id, root(), &[file("a.rs", "h1", Some("um"))], &[])
                .unwrap()
        );
    }
    assert_eq!(
        env.db.external_edit_content("h1").unwrap().as_deref(),
        Some(&b"um"[..])
    );

    env.db
        .record_seen_files(one.id, root(), &[file("a.rs", "h2", Some("dois"))], &[])
        .unwrap();
    assert!(env.db.external_edit_content("h1").unwrap().is_some());
    env.db
        .record_seen_files(two.id, root(), &[], &["a.rs".to_owned()])
        .unwrap();

    assert_eq!(env.db.external_edit_content("h1").unwrap(), None);
    assert!(env.db.external_edit_content("h2").unwrap().is_some());
    let base = env.db.external_edit_base(two.id, root()).unwrap().unwrap();
    assert!(base.files.is_empty());
}

#[test]
fn a_scan_of_an_unchanged_seen_file_keeps_it_seen_with_its_content() {
    let mut env = env();
    let thread = env.thread();
    env.db
        .save_external_edit_base(thread.id, root(), &BaseChange::default())
        .unwrap();
    env.db
        .record_seen_files(thread.id, root(), &[written("a.rs", "h1", "um")], &[])
        .unwrap();

    let scanned = BaseWrite {
        mtime: Some(9),
        ..file("a.rs", "h1", None)
    };
    env.db
        .save_external_edit_base(
            thread.id,
            root(),
            &BaseChange {
                files: vec![scanned],
                ..BaseChange::default()
            },
        )
        .unwrap();

    let base = env
        .db
        .external_edit_base(thread.id, root())
        .unwrap()
        .unwrap();
    let seen = &base.files["a.rs"];
    assert!(seen.seen && seen.stored, "{seen:?}");
    assert_eq!(seen.mtime, Some(9));
    assert!(env.db.external_edit_content("h1").unwrap().is_some());
    let other = env.thread();
    assert!(author(&env, other.id, "h1").is_some());
}

#[test]
fn seen_files_wait_for_the_first_scan_of_the_folder() {
    let mut env = env();
    let thread = env.thread();

    let recorded = env
        .db
        .record_seen_files(thread.id, root(), &[file("a.rs", "h1", Some("um"))], &[])
        .unwrap();

    assert!(!recorded);
    assert_eq!(env.db.external_edit_base(thread.id, root()).unwrap(), None);
    assert_eq!(env.db.external_edit_content("h1").unwrap(), None);
}

#[test]
fn the_writer_of_a_hash_is_the_other_thread_whose_tool_wrote_it_last() {
    let mut env = env();
    let (reader, first, second) = (env.thread(), env.thread(), env.thread());
    for thread in [&reader, &first, &second] {
        env.db
            .save_external_edit_base(thread.id, root(), &BaseChange::default())
            .unwrap();
    }
    env.db
        .record_seen_files(first.id, root(), &[written("a.rs", "h1", "um")], &[])
        .unwrap();
    env.clock.advance(1_000);
    env.db
        .record_seen_files(second.id, root(), &[written("a.rs", "h1", "um")], &[])
        .unwrap();
    env.db
        .record_seen_files(reader.id, root(), &[written("a.rs", "h1", "um")], &[])
        .unwrap();

    let latest = author(&env, reader.id, "h1").unwrap();
    assert_eq!(
        latest.thread, second.id,
        "a mais recente, e a própria thread fica de fora"
    );
    assert_eq!(latest.path, root().join("a.rs"));
    assert_eq!(latest.at.as_millis(), START.as_millis() + 1_000);
    assert_eq!(latest.title.as_deref(), Some("Thread"));
    assert_eq!(author(&env, second.id, "h1").unwrap().thread, reader.id);

    // Uma leitura do mesmo hash mantém a autoria; uma gravação de outro hash a troca, e o apagar
    // do arquivo pela tool a tira.
    env.db
        .record_seen_files(first.id, root(), &[file("a.rs", "h1", Some("um"))], &[])
        .unwrap();
    env.db
        .record_seen_files(second.id, root(), &[written("a.rs", "h2", "dois")], &[])
        .unwrap();
    assert_eq!(author(&env, reader.id, "h1").unwrap().thread, first.id);
    env.db
        .record_seen_files(first.id, root(), &[], &["a.rs".to_owned()])
        .unwrap();
    assert_eq!(author(&env, reader.id, "h1"), None);

    let authors = env
        .db
        .external_edit_authors(
            reader.id,
            &[
                (root().join("a.rs"), "h2".to_owned()),
                (root().join("b.rs"), "h2".to_owned()),
            ],
        )
        .unwrap();
    assert_eq!(authors.len(), 1, "{authors:?}");
    assert_eq!(authors[&root().join("a.rs")].thread, second.id);
}

#[test]
fn a_tool_write_marks_the_author_without_a_base_and_a_child_counts_for_its_mother() {
    let mut env = env();
    let mother = env.thread();
    let version = env.version(&mother);
    let child = env
        .db
        .child_thread(mother.id, &SessionId::new("sub-1"), version)
        .unwrap();
    env.db
        .save_external_edit_base(mother.id, root(), &BaseChange::default())
        .unwrap();

    // A filha nunca varreu a pasta, como com `external_edits.enabled: false`.
    let recorded = env
        .db
        .record_seen_files(child.id, root(), &[written("a.rs", "h1", "um")], &[])
        .unwrap();

    assert!(!recorded, "sem base, só a autoria fica");
    assert_eq!(env.db.external_edit_base(child.id, root()).unwrap(), None);
    assert_eq!(
        author(&env, mother.id, "h1").map(|writer| writer.thread),
        Some(child.id),
        "a edição da filha conta como externa para a mãe, com a autoria (K24)"
    );
    env.db.clear_external_edit_base(child.id).unwrap();
    assert!(author(&env, mother.id, "h1").is_some());
    env.db.delete_thread(child.id).unwrap();
    assert_eq!(author(&env, mother.id, "h1"), None);
}

#[test]
fn clearing_or_deleting_the_thread_takes_its_base_and_unused_contents() {
    let mut env = env();
    let (kept, cleared) = (env.thread(), env.thread());
    for (thread, hash) in [(&kept, "h1"), (&cleared, "h2")] {
        env.db
            .save_external_edit_base(thread.id, root(), &BaseChange::default())
            .unwrap();
        env.db
            .record_seen_files(thread.id, root(), &[file("a.rs", hash, Some(hash))], &[])
            .unwrap();
    }

    assert!(env.db.clear_external_edit_base(cleared.id).unwrap());
    assert!(!env.db.clear_external_edit_base(cleared.id).unwrap());
    assert_eq!(env.db.external_edit_base(cleared.id, root()).unwrap(), None);
    assert_eq!(env.db.external_edit_content("h2").unwrap(), None);

    env.db.delete_thread(kept.id).unwrap();
    assert_eq!(env.db.external_edit_content("h1").unwrap(), None);
    assert_eq!(
        env.db.external_edit_base(cleared.id, root()).unwrap(),
        None::<ExternalEditBase>
    );
}
