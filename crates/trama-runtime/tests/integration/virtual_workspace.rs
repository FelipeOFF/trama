//! O workspace virtual pela API do runtime (#131, K31 a K38): criar pela lista de membros na
//! setting `workspace.members`, abrir um membro e trabalhar em todos numa thread.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{Env, TestServer};
use serde_json::{Value, json};
use trama_core::WorkspaceKind;
use trama_runtime::{MemberWarning, VirtualWorkspace};

/// Um repositório git com um commit.
pub fn repo(path: &Path) {
    fs::create_dir_all(path).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "inicio",
        ],
    ] {
        let status = Command::new("git")
            .args(args)
            .current_dir(path)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .unwrap();
        assert!(status.success());
    }
}

/// Dois membros em lugares diferentes: `trama`, com git, e `api`, sem.
pub struct Members {
    pub trama: PathBuf,
    pub api: PathBuf,
}

impl Members {
    pub fn new(env: &Env) -> Self {
        let base = fs::canonicalize(env.dir.path()).unwrap();
        let trama = base.join("Projects/trama");
        repo(&trama);
        let api = base.join("work/api");
        fs::create_dir_all(&api).unwrap();
        Self { trama, api }
    }

    pub fn list(&self) -> Vec<(String, PathBuf)> {
        vec![
            ("trama".to_owned(), self.trama.clone()),
            ("api".to_owned(), self.api.clone()),
        ]
    }
}

pub async fn create(env: &Env, members: &Members) -> VirtualWorkspace {
    env.runtime
        .create_virtual_workspace("espalhado", &members.list())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn creating_a_virtual_workspace_writes_the_members_setting_in_the_managed_folder() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);

    let created = create(&env, &members).await;

    assert_eq!(created.warnings, []);
    let workspace = &created.opened.workspace;
    assert_eq!(workspace.kind, WorkspaceKind::Virtual);
    let managed = fs::canonicalize(env.instance().join("workspaces"))
        .unwrap()
        .join(workspace.id.to_string());
    assert_eq!(created.opened.checkout.root, managed);
    assert_eq!(created.settings, managed.join(".trama/settings.json"));
    let written: Value = serde_json::from_slice(&fs::read(&created.settings).unwrap()).unwrap();
    assert_eq!(
        written["workspace"]["members"],
        json!({
            "trama": members.trama.display().to_string(),
            "api": members.api.display().to_string(),
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_a_member_reads_the_setting_again_and_points_at_the_virtual_root() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let members = Members::new(&env);
    let created = create(&env, &members).await;
    let other = fs::canonicalize(env.dir.path()).unwrap().join("work/web");
    fs::create_dir_all(&other).unwrap();
    let settings = json!({ "workspace": { "members": {
        "trama": members.trama,
        "web": "~/../work/web",
    } } });
    fs::write(&created.settings, settings.to_string()).unwrap();
    // O `~/` vale a pasta home do runtime.
    fs::create_dir_all(env.home()).unwrap();

    let opened = env.runtime.open_workspace(&members.trama).await.unwrap();

    assert_eq!(opened.opened.workspace.id, created.opened.workspace.id);
    assert_eq!(opened.virtual_root, Some(created.opened.checkout.id));
    assert_eq!(opened.member_warnings, []);
    let listed = env
        .other_connection()
        .members(created.opened.workspace.id)
        .unwrap();
    let aliases: Vec<(&str, &Path)> = listed
        .iter()
        .map(|member| (member.alias.as_str(), member.root.as_path()))
        .collect();
    assert_eq!(
        aliases,
        [("trama", members.trama.as_path()), ("web", other.as_path())]
    );
    let left = env.runtime.open_workspace(&members.api).await.unwrap();
    assert_eq!(left.virtual_root, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_member_comes_back_as_a_warning_with_the_reason() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let base = fs::canonicalize(env.dir.path()).unwrap();
    let mono = base.join("mono");
    repo(&mono.join("lib"));
    env.runtime.open_workspace(&mono).await.unwrap();

    let created = env
        .runtime
        .create_virtual_workspace("espalhado", &[("lib".to_owned(), mono.join("lib"))])
        .await
        .unwrap();

    assert!(
        matches!(&created.warnings[..], [MemberWarning::Refused { alias, .. }] if alias == "lib"),
        "{:?}",
        created.warnings
    );
}
