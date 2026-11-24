//! O workspace virtual (#131): um workspace sem pasta própria, com a raiz numa pasta gerenciada e
//! uma lista de membros, pastas em caminhos quaisquer, cada uma com um apelido.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::git;
use tempfile::TempDir;
use trama_core::{Availability, Vcs, WorkspaceKind};
use trama_db::{Db, MemberRefusal, MemberWarning, Opened};

struct Env {
    dir: TempDir,
    db: Db,
}

fn env() -> Env {
    let (dir, _clock, db) = common::temp_db();
    Env { dir, db }
}

impl Env {
    fn path(&self, name: &str) -> PathBuf {
        fs::canonicalize(self.dir.path()).unwrap().join(name)
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn repo(&self, name: &str) -> PathBuf {
        let repo = self.folder(name);
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
        repo
    }

    /// Um workspace virtual novo, com a pasta gerenciada em `home/workspaces/<id>`.
    fn virtual_workspace(&mut self) -> Opened {
        let managed = self.path("home/workspaces");
        self.db
            .create_virtual_workspace("espalhado", &managed)
            .unwrap()
    }

    fn members(&mut self, opened: &Opened, members: &[(&str, &Path)]) -> Vec<MemberWarning> {
        let members: Vec<(String, PathBuf)> = members
            .iter()
            .map(|(alias, path)| ((*alias).to_owned(), path.to_path_buf()))
            .collect();
        self.db.set_members(opened.workspace.id, &members).unwrap()
    }
}

#[test]
fn a_virtual_workspace_lists_members_with_and_without_git_by_alias() {
    let mut env = env();
    let trama = env.repo("Projects/trama");
    let api = env.folder("work/api");
    let opened = env.virtual_workspace();

    let warnings = env.members(&opened, &[("trama", &trama), ("api", &api)]);

    assert_eq!(warnings, []);
    assert_eq!(opened.workspace.kind, WorkspaceKind::Virtual);
    let managed = env
        .path("home/workspaces")
        .join(opened.workspace.id.to_string());
    assert_eq!(opened.checkout.root, managed);
    assert!(managed.join(".trama").is_dir());
    let members = env.db.members(opened.workspace.id).unwrap();
    let shown: Vec<(&str, &Path, Vcs)> = members
        .iter()
        .map(|member| (member.alias.as_str(), member.root.as_path(), member.vcs))
        .collect();
    assert_eq!(
        shown,
        [
            ("api", api.as_path(), Vcs::None),
            ("trama", trama.as_path(), Vcs::Git)
        ]
    );
    assert!(members[0].repository.is_none());
    let repositories = env.db.repositories(opened.workspace.id).unwrap();
    assert_eq!(repositories.len(), 1);
    assert_eq!(repositories[0].repository.path, Path::new("trama"));
    assert_eq!(repositories[0].dir, trama);
    assert_eq!(repositories[0].availability, Availability::Available);
    assert_eq!(Some(repositories[0].repository.id), members[1].repository);
}

#[test]
fn opening_a_member_opens_the_virtual_workspace_in_the_member_checkout() {
    let mut env = env();
    let trama = env.repo("Projects/trama");
    let opened = env.virtual_workspace();
    env.members(&opened, &[("trama", &trama)]);
    let member = env.db.members(opened.workspace.id).unwrap().remove(0);

    fs::create_dir(trama.join("src")).unwrap();

    let direct = env.db.open_workspace(&trama).unwrap();
    let inside = env.db.open_workspace(&trama.join("src")).unwrap();

    for opened_member in [direct, inside] {
        assert_eq!(opened_member.workspace.id, opened.workspace.id);
        assert_eq!(opened_member.checkout.id, member.checkout);
    }
}

#[test]
fn the_thread_at_the_virtual_root_sees_every_member_and_keeps_its_primary() {
    let mut env = env();
    let trama = env.repo("Projects/trama");
    let api = env.folder("work/api");
    let opened = env.virtual_workspace();
    env.members(&opened, &[("trama", &trama), ("api", &api)]);
    let members = env.db.members(opened.workspace.id).unwrap();
    let thread = env
        .db
        .create_thread_with_primary(opened.checkout.id, Some(members[1].checkout))
        .unwrap();

    let scope = env.db.thread_scope(thread.id).unwrap();

    assert_eq!(scope.root, opened.checkout.root);
    let aliases: Vec<&str> = scope.members.iter().map(|m| m.alias.as_str()).collect();
    assert_eq!(aliases, ["api", "trama"]);
    assert_eq!(scope.primary().map(|m| m.alias.as_str()), Some("trama"));
    assert_eq!(scope.repositories.len(), 1);
}

#[test]
fn a_member_thread_only_sees_its_member() {
    let mut env = env();
    let trama = env.repo("Projects/trama");
    let api = env.folder("work/api");
    let opened = env.virtual_workspace();
    env.members(&opened, &[("trama", &trama), ("api", &api)]);
    let member = env.db.open_workspace(&api).unwrap();
    let thread = env.db.create_thread(member.checkout.id, None).unwrap();

    let scope = env.db.thread_scope(thread.id).unwrap();

    assert_eq!(scope.root, api);
    assert!(scope.members.is_empty());
}

#[test]
fn a_member_that_is_the_root_of_its_own_workspace_comes_with_its_threads() {
    let mut env = env();
    let old = env.repo("Projects/old");
    let own = env.db.open_workspace(&old).unwrap();
    let thread = env
        .db
        .create_thread(own.checkout.id, Some("velha"))
        .unwrap();
    let opened = env.virtual_workspace();

    let warnings = env.members(&opened, &[("old", &old)]);

    assert_eq!(
        warnings,
        [MemberWarning::Adopted {
            alias: "old".to_owned(),
            root: old.clone(),
            workspace: "old".to_owned(),
        }]
    );
    let moved = env.db.thread(thread.id).unwrap();
    assert_eq!(moved.workspace_id, opened.workspace.id);
    assert_eq!(moved.checkout_id, own.checkout.id);
    let members = env.db.members(opened.workspace.id).unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0].checkout, own.checkout.id);
    assert_eq!(
        env.db.open_workspace(&old).unwrap().workspace.id,
        opened.workspace.id
    );
    assert!(env.db.workspace(own.workspace.id).is_err());
}

#[test]
fn an_inner_repository_of_another_workspace_is_refused_with_the_reason() {
    let mut env = env();
    let mono = env.folder("Projects/mono");
    let lib = env.repo("Projects/mono/lib");
    let other = env.db.open_workspace(&mono).unwrap();
    let opened = env.virtual_workspace();

    let warnings = env.members(&opened, &[("lib", &lib)]);

    assert_eq!(
        warnings,
        [MemberWarning::Refused {
            alias: "lib".to_owned(),
            root: lib.clone(),
            reason: MemberRefusal::InsideWorkspace {
                workspace: "mono".to_owned(),
                root: mono.clone(),
            },
        }]
    );
    let message = warnings[0].to_string();
    assert!(message.contains("mono"), "{message}");
    assert!(env.db.members(opened.workspace.id).unwrap().is_empty());
    assert_eq!(
        env.db.open_workspace(&lib).unwrap().workspace.id,
        other.workspace.id
    );
}

#[test]
fn a_missing_folder_or_one_inside_another_member_does_not_enter() {
    let mut env = env();
    let trama = env.repo("Projects/trama");
    let inner = env.folder("Projects/trama/docs");
    let gone = env.path("gone");
    let opened = env.virtual_workspace();

    let warnings = env.members(
        &opened,
        &[("trama", &trama), ("docs", &inner), ("x", &gone)],
    );

    assert_eq!(
        warnings,
        [
            MemberWarning::Refused {
                alias: "docs".to_owned(),
                root: inner.clone(),
                reason: MemberRefusal::InsideMember {
                    alias: "trama".to_owned()
                },
            },
            MemberWarning::Missing {
                alias: "x".to_owned(),
                path: gone.clone(),
            },
        ]
    );
    let aliases: Vec<String> = env
        .db
        .members(opened.workspace.id)
        .unwrap()
        .into_iter()
        .map(|member| member.alias)
        .collect();
    assert_eq!(aliases, ["trama"]);
}

#[test]
fn a_member_left_out_of_the_list_stops_being_a_member() {
    let mut env = env();
    let trama = env.repo("Projects/trama");
    let api = env.folder("work/api");
    let opened = env.virtual_workspace();
    env.members(&opened, &[("trama", &trama), ("api", &api)]);

    env.members(&opened, &[("core", &trama)]);

    let members = env.db.members(opened.workspace.id).unwrap();
    let aliases: Vec<&str> = members.iter().map(|m| m.alias.as_str()).collect();
    assert_eq!(aliases, ["core"]);
    let repositories = env.db.repositories(opened.workspace.id).unwrap();
    assert_eq!(repositories[0].repository.path, Path::new("core"));
}

#[test]
fn the_sync_of_the_virtual_root_syncs_each_member_and_leaves_the_alias_links_out() {
    let mut env = env();
    let trama = env.repo("Projects/trama");
    let api = env.folder("work/api");
    fs::write(api.join("rotas.rs"), "fn x() {}\n").unwrap();
    let opened = env.virtual_workspace();
    env.members(&opened, &[("trama", &trama), ("api", &api)]);
    std::os::unix::fs::symlink(&api, opened.checkout.root.join("api")).unwrap();
    let members = env.db.members(opened.workspace.id).unwrap();

    let synced = env.db.sync_checkout(opened.checkout.id).unwrap();

    assert!(synced.warnings.is_empty(), "{:?}", synced.warnings);
    let root_files: Vec<PathBuf> = env
        .db
        .timeline_files(synced.timeline.id)
        .unwrap()
        .into_iter()
        .map(|file| file.path)
        .collect();
    assert!(
        !root_files.iter().any(|path| path.starts_with("api")),
        "{root_files:?}"
    );
    let api_timeline = env
        .db
        .mounted_timeline(members[0].checkout)
        .unwrap()
        .unwrap();
    let api_files: Vec<PathBuf> = env
        .db
        .timeline_files(api_timeline.id)
        .unwrap()
        .into_iter()
        .map(|file| file.path)
        .collect();
    assert!(
        api_files.contains(&PathBuf::from("rotas.rs")),
        "{api_files:?}"
    );
}

#[test]
fn a_thread_at_the_virtual_root_shares_the_checkout_with_a_thread_in_any_member() {
    let mut env = env();
    let trama = env.repo("Projects/trama");
    let api = env.folder("work/api");
    let opened = env.virtual_workspace();
    env.members(&opened, &[("trama", &trama), ("api", &api)]);
    let members = env.db.members(opened.workspace.id).unwrap();
    let whole = env
        .db
        .create_thread_with_primary(opened.checkout.id, Some(members[1].checkout))
        .unwrap();
    let in_trama = env
        .db
        .create_thread(members[1].checkout, Some("trama"))
        .unwrap();
    let in_api = env
        .db
        .create_thread(members[0].checkout, Some("api"))
        .unwrap();
    let mut turns = Vec::new();
    for thread in [&whole, &in_trama, &in_api] {
        let (turn, _) = env
            .db
            .submit_prompt(
                thread.id,
                common::text("oi"),
                common::model(),
                thread.mutation_version,
            )
            .unwrap()
            .turn()
            .unwrap();
        env.db
            .claim_turn(
                turn.id,
                trama_core::LeaseOwnerId::new(),
                std::time::Duration::from_secs(3_600),
            )
            .unwrap();
        turns.push(turn.id);
    }

    let seen = |env: &Env, turn| -> Vec<trama_core::ThreadId> {
        env.db
            .checkout_threads(turn)
            .unwrap()
            .into_iter()
            .map(|other| other.thread)
            .collect()
    };

    assert_eq!(seen(&env, turns[0]), [in_trama.id, in_api.id]);
    assert_eq!(seen(&env, turns[1]), [whole.id]);
    assert_eq!(seen(&env, turns[2]), [whole.id]);
}
