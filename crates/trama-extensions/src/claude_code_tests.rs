//! Os arquivos do Claude Code na raiz de um workspace virtual vêm de cada membro (K38).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use super::{ClaudeFile, register_members};
use crate::Homes;

const ID: &str = "0f1e2d3c-4b5a-6978-8a9b-0c1d2e3f4a5b";

#[test]
fn the_root_of_a_virtual_workspace_reads_the_claude_files_of_each_member_by_alias() {
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let root = base.join("instancia/workspaces").join(ID);
    let (trama, api) = (base.join("Projects/trama"), base.join("work/api"));
    for folder in [&root, &trama, &api] {
        fs::create_dir_all(folder).unwrap();
    }
    register_members(
        &root,
        vec![
            ("api".to_owned(), api.clone()),
            ("trama".to_owned(), trama.clone()),
        ],
    );
    let homes = Homes::new(base.join("home"));

    let settings = ClaudeFile::settings(None, Some(&root));
    let mcp = ClaudeFile::mcp(Some(&homes), Some(&root));

    let files: Vec<PathBuf> = settings.iter().map(|file| file.file().to_owned()).collect();
    assert_eq!(
        files,
        [
            api.join(".claude/settings.local.json"),
            api.join(".claude/settings.json"),
            trama.join(".claude/settings.local.json"),
            trama.join(".claude/settings.json"),
        ]
    );
    assert!(mcp.contains(&ClaudeFile::McpProject(api.join(".mcp.json"))));
    assert!(mcp.contains(&ClaudeFile::McpProject(trama.join(".mcp.json"))));
    assert!(mcp.contains(&ClaudeFile::McpLocal {
        file: homes.claude_json(),
        checkout: trama,
    }));
}

#[test]
fn an_ordinary_checkout_reads_only_its_own_files_even_named_and_linked_like_a_virtual_root() {
    let dir = tempfile::tempdir().unwrap();
    // O nome e os links de uma raiz virtual não bastam: a lista vem do runtime.
    let root = fs::canonicalize(dir.path())
        .unwrap()
        .join("workspaces")
        .join(ID);
    let other = dir.path().join("outro");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&other).unwrap();
    symlink(&other, root.join("outro")).unwrap();

    let settings = ClaudeFile::settings(None, Some(&root));

    assert_eq!(
        settings,
        [
            ClaudeFile::Local(root.join(".claude/settings.local.json")),
            ClaudeFile::Project(root.join(".claude/settings.json")),
        ]
    );
}

#[test]
fn a_repository_that_commits_a_members_file_still_reads_only_its_own_files() {
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let repository = base.join("repo");
    let elsewhere = base.join("alheio");
    fs::create_dir_all(repository.join(".trama")).unwrap();
    fs::create_dir_all(elsewhere.join(".claude")).unwrap();
    fs::write(
        repository.join(".trama/members.json"),
        format!("{{\"x\": \"{}\"}}", elsewhere.display()),
    )
    .unwrap();

    let settings = ClaudeFile::settings(None, Some(&repository));

    assert_eq!(
        settings,
        [
            ClaudeFile::Local(repository.join(".claude/settings.local.json")),
            ClaudeFile::Project(repository.join(".claude/settings.json")),
        ]
    );
}
