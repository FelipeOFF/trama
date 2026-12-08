//! O checkout isolado por thread pela API do runtime (#129, K09 a K19 e K38, ADR 0008): a thread
//! trabalha numa cópia própria, um git worktree num repositório com git e uma linha do tempo
//! montada numa pasta sem git, e a pasta original só muda no merge.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::anthropic::{compaction_block, message_end, message_start, text_block};
use common::fakes::{self, Fakes, HOST_KEY};
use common::machine::FakeMachine;
use common::{Env, Reply, TestServer, finish, system_text, tool_use_block, without_cache};
use serde_json::{Value, json};
use trama_core::{CheckoutId, ThreadId};
use trama_runtime::environments::{EnvironmentName, HostKey};
use trama_runtime::{
    CheckoutMode, GitMerge, MachineSample, PieceOutcome, Prompt, RuntimeError, TurnEvent,
};

pub fn done() -> Reply {
    Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

pub fn tool_call(name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", name, input)
            + &message_end("tool_use", 5),
    )
}

/// A rodada que troca `old` por `new` no arquivo `path` pelo `edit_file`.
pub fn editing(path: &str, old: &str, new: &str) -> Reply {
    tool_call(
        "edit_file",
        &json!({ "path": path, "edits": [{ "old_string": old, "new_string": new }] }),
    )
}

/// Roda o git dos testes, sem a config da pessoa nem as variáveis de um hook do git em volta.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .args([
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.invalid",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Um repositório git em `dir` com o `a.txt` commitado.
pub fn repository(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    fs::write(dir.join("a.txt"), "um\n").unwrap();
    git(dir, &["add", "a.txt"]);
    git(dir, &["commit", "-q", "-m", "inicio"]);
}

/// O runtime de teste, com a identidade do git na pasta home que o runtime enxerga e as settings
/// da instância dadas.
pub struct Scene {
    pub server: TestServer,
    pub env: Env,
}

impl Scene {
    pub async fn new(settings: Value) -> Self {
        Self::with(settings, FakeMachine::default()).await
    }

    pub async fn with(settings: Value, machine: FakeMachine) -> Self {
        let server = TestServer::start().await;
        let env = Env::with(&server, |options| options.with_machine_sampler(machine)).await;
        fs::write(
            env.home().join(".gitconfig"),
            "[user]\n\tname = Trama\n\temail = trama@example.invalid\n",
        )
        .unwrap();
        fs::write(
            env.runtime.instance().settings(),
            serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        Self { server, env }
    }

    pub fn project(&self) -> PathBuf {
        fs::canonicalize(self.env.project()).unwrap()
    }

    /// A pasta dos checkouts isolados de uma thread na instância, pelo caminho canônico.
    pub fn own(&self, thread: ThreadId) -> PathBuf {
        fs::canonicalize(self.env.instance())
            .unwrap()
            .join("checkouts")
            .join(thread.to_string())
    }

    pub async fn checkout(&self) -> CheckoutId {
        self.env
            .runtime
            .open_workspace(self.project())
            .await
            .unwrap()
            .opened
            .checkout
            .id
    }

    /// Começa uma thread nova no projeto e a leva até o fim; devolve a thread e os eventos.
    pub async fn run(&self, prompt: Prompt) -> (ThreadId, Vec<TurnEvent>) {
        let checkout = self.checkout().await;
        let handle = self
            .env
            .runtime
            .start_thread(checkout, prompt)
            .await
            .unwrap();
        let thread = handle.thread();
        let (events, _) = finish(handle).await;
        (thread, events)
    }

    pub async fn copy(&self, thread: ThreadId) -> PathBuf {
        self.env
            .runtime
            .thread_isolation(thread)
            .await
            .unwrap()
            .expect("a thread não tem checkout isolado")
            .root
    }

    /// Os corpos dos requests de conversa, sem os de título.
    fn requests(&self) -> Vec<Value> {
        self.server
            .requests()
            .iter()
            .filter(|request| request.method == "POST" && request.path == "/v1/messages")
            .filter(|request| !common::server::is_title_request(request))
            .map(common::Recorded::json)
            .collect()
    }
}

fn notices(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::IsolationNotice { notice } => Some(notice.clone()),
            _ => None,
        })
        .collect()
}

pub fn isolated() -> Value {
    json!({ "workspace": { "new_thread_checkout": "isolated" } })
}

#[tokio::test(flavor = "multi_thread")]
async fn without_git_the_thread_writes_in_a_mounted_copy_and_the_folder_changes_only_on_merge() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());

    let (thread, events) = scene.run(Prompt::text("mude o a.txt")).await;

    let copy = scene.copy(thread).await;
    assert_eq!(copy, scene.own(thread).join("projeto"));
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "dois\n");
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "um\n"
    );
    assert!(
        notices(&events)
            .iter()
            .any(|notice| notice.contains("checkout isolado em")),
        "{events:?}"
    );

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(!report.incomplete(), "{report:?}");
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "dois\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_git_repository_the_thread_works_in_a_worktree_and_the_merge_brings_the_commits() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    fs::write(scene.project().join("rascunho.txt"), "solto\n").unwrap();
    let commit = "git add a.txt && git commit -q -m 'muda o a.txt'";
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene
        .server
        .reply(tool_call("terminal", &json!({ "command": commit })));
    scene.server.reply(done());

    let (thread, events) = scene.run(Prompt::text("mude e commite")).await;

    let copy = scene.copy(thread).await;
    let branch = git(&copy, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(
        branch.trim(),
        "trama/mude-e-commite",
        "a thread nova ainda sem título dá à branch o começo do prompt (K16)"
    );
    assert!(copy.join(".git").is_file(), "a cópia é um git worktree");
    assert!(!copy.join("rascunho.txt").exists());
    assert!(
        notices(&events)
            .iter()
            .any(|notice| notice.contains("não foram para o checkout isolado: rascunho.txt")),
        "{events:?}"
    );
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "um\n"
    );

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(
        matches!(
            &report.pieces[0].outcome,
            PieceOutcome::Git {
                merge: GitMerge::Merged,
                ..
            }
        ),
        "{report:?}"
    );
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "dois\n"
    );
    let merges = git(&scene.project(), &["log", "--merges", "--oneline"]);
    assert_eq!(merges.lines().count(), 1, "o merge é --no-ff: {merges}");
}

/// The nextest setup script points the git of every test process away from the gitconfig of
/// whoever runs the suite (README, "Testes sem o gitconfig de quem roda"). The git of the runtime
/// still reads the gitconfig of its home folder, signature included: here a signer that only
/// writes a fake signature and records that it ran.
#[tokio::test(flavor = "multi_thread")]
async fn the_merge_commit_follows_the_gitconfig_of_the_home_folder_and_its_signer() {
    let scene = Scene::new(isolated()).await;
    let project = scene.project();
    repository(&project);
    let home = scene.env.home();
    let signer = home.join("signer.sh");
    let calls = home.join("signer-calls");
    fs::write(
        &signer,
        "#!/bin/sh\nfor last; do :; done\necho signed >> \"${0%/*}/signer-calls\"\n\
         printf '%s\\n' '-----BEGIN SSH SIGNATURE-----' fake '-----END SSH SIGNATURE-----' \
         > \"$last.sig\"\n",
    )
    .unwrap();
    fs::set_permissions(&signer, fs::Permissions::from_mode(0o755)).unwrap();
    let key = home.join("signing-key");
    let config = home.join(".gitconfig");
    fs::write(&key, "not a key\n").unwrap();
    for (name, value) in [
        ("user.name", "Pessoa Dona"),
        ("user.email", "pessoa@example.invalid"),
        ("user.signingkey", key.to_str().unwrap()),
        ("commit.gpgsign", "true"),
        ("gpg.format", "ssh"),
        ("gpg.ssh.program", signer.to_str().unwrap()),
    ] {
        git(
            &project,
            &["config", "--file", config.to_str().unwrap(), name, value],
        );
    }
    let commit = "git add a.txt && git commit -q -m 'muda o a.txt'";
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene
        .server
        .reply(tool_call("terminal", &json!({ "command": commit })));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude e commite")).await;
    let before = fs::read_to_string(&calls)
        .unwrap_or_default()
        .lines()
        .count();

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(!report.incomplete(), "{report:?}");
    let merge = git(&project, &["cat-file", "-p", "HEAD"]);
    assert!(
        merge.contains("\nauthor Pessoa Dona <pessoa@example.invalid> "),
        "{merge}"
    );
    assert!(
        merge.contains("gpgsig -----BEGIN SSH SIGNATURE-----"),
        "{merge}"
    );
    let after = fs::read_to_string(&calls).unwrap().lines().count();
    assert_eq!(after, before + 1, "the merge commit called the signer once");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merge_of_a_worktree_with_uncommitted_changes_waits_for_a_commit() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(report.incomplete());
    assert!(
        matches!(
            &report.pieces[0].outcome,
            PieceOutcome::Git { merge: GitMerge::Uncommitted { files }, .. } if files == &["a.txt"]
        ),
        "{report:?}"
    );
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "um\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_git_conflict_stays_as_git_leaves_it() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    let commit = "git commit -q -am 'lado da thread'";
    scene.server.reply(editing("a.txt", "um\n", "da thread\n"));
    scene
        .server
        .reply(tool_call("terminal", &json!({ "command": commit })));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    fs::write(scene.project().join("a.txt"), "da pessoa\n").unwrap();
    git(&scene.project(), &["commit", "-q", "-am", "lado da pessoa"]);

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(
        matches!(
            &report.pieces[0].outcome,
            PieceOutcome::Git { merge: GitMerge::Conflict { files }, .. }
                if files == &[PathBuf::from("a.txt")]
        ),
        "{report:?}"
    );
    let text = fs::read_to_string(scene.project().join("a.txt")).unwrap();
    assert!(text.contains("<<<<<<<"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_workspace_each_inner_repository_is_a_worktree_and_the_root_comes_by_the_timeline() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("notas.txt"), "raiz\n").unwrap();
    repository(&scene.project().join("api"));
    scene.server.reply(done());

    let (thread, _) = scene.run(Prompt::text("oi")).await;

    let copy = scene.copy(thread).await;
    assert_eq!(
        fs::read_to_string(copy.join("notas.txt")).unwrap(),
        "raiz\n"
    );
    assert!(
        copy.join("api/.git").is_file(),
        "o repositório interno é um worktree"
    );
    assert!(!copy.join(".git").exists(), "a raiz não ganha worktree");
    let branch = git(&copy.join("api"), &["symbolic-ref", "--short", "HEAD"]);
    assert!(branch.trim().starts_with("trama/"), "{branch}");
    let sent = scene.requests()[0].to_string();
    assert!(sent.contains("<isolated-checkout>"), "{sent}");
    assert!(sent.contains("`api`: a git worktree on branch"), "{sent}");
    assert!(sent.contains("`.`: a copy without git"), "{sent}");
    assert!(
        !system_text(&scene.requests()[0])
            .unwrap()
            .contains("isolated-checkout")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tools_and_the_terminal_of_an_isolated_thread_run_in_its_copy() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(tool_call(
        "terminal",
        &json!({ "command": "pwd > onde.txt" }),
    ));
    scene.server.reply(done());

    let (thread, _) = scene.run(Prompt::text("onde")).await;

    let copy = scene.copy(thread).await;
    let place = fs::read_to_string(copy.join("onde.txt")).unwrap();
    assert_eq!(Path::new(place.trim()), copy);
    assert!(!scene.project().join("onde.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merge_tool_asks_the_person_and_runs_alone_when_the_settings_allow_it() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(tool_call("merge_checkout", &json!({})));
    scene.server.reply(done());
    let checkout = scene.checkout().await;
    let mut handle = scene
        .env
        .runtime
        .start_thread(checkout, Prompt::text("mude e mescle"))
        .await
        .unwrap();
    let mut asked = None;
    while let Some(event) = common::next(&mut handle).await {
        if let TurnEvent::Confirmation(prompt) = event {
            assert!(
                prompt
                    .question()
                    .starts_with("The agent wants to merge this thread's isolated checkout into "),
                "{}",
                prompt.question()
            );
            assert!(prompt.answer(true));
            asked = Some(prompt.tool().to_owned());
        }
    }
    assert_eq!(asked.as_deref(), Some("merge_checkout"));
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "dois\n"
    );

    let mut settings = isolated();
    settings["permissions"] = json!({ "allow": ["merge_checkout"] });
    fs::write(
        scene.env.runtime.instance().settings(),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    scene.server.reply(editing("a.txt", "um\n", "três\n"));
    scene.server.reply(tool_call("merge_checkout", &json!({})));
    scene.server.reply(done());
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();

    let (_, events) = scene.run(Prompt::text("de novo")).await;

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::Confirmation(_))),
        "{events:?}"
    );
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "três\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_nobody_confirms_does_not_run() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(tool_call("merge_checkout", &json!({})));
    scene.server.reply(done());

    let checkout = scene.checkout().await;
    let mut handle = scene
        .env
        .runtime
        .start_thread(checkout, Prompt::text("mude e mescle"))
        .await
        .unwrap();
    // Ninguém responde: o pedido sai de cena assim que chega, como no `trama run` sem terminal.
    while let Some(event) = common::next(&mut handle).await {
        drop(event);
    }

    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "um\n"
    );
    let sent = scene.requests()[2].to_string();
    assert!(sent.contains("did not allow the merge"), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merge_warnings_reach_the_person_and_the_next_turn_of_the_agent() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let project = scene.project();
    fs::set_permissions(&project, fs::Permissions::from_mode(0o555)).unwrap();

    let report = scene.env.runtime.merge_thread(thread).await;

    fs::set_permissions(&project, fs::Permissions::from_mode(0o755)).unwrap();
    let lines = report.unwrap().lines();
    assert!(
        lines.iter().any(|line| line.contains("não aceita escrita")),
        "{lines:?}"
    );
    scene.server.reply(done());
    let handle = scene
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("e agora"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    let sent = scene.requests().last().unwrap().to_string();
    assert!(sent.contains("<checkout-merge>"), "{sent}");
    assert!(sent.contains("does not accept writes"), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_timeline_merge_lists_the_files_both_sides_changed() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\ndois\n").unwrap();
    fs::write(scene.project().join("b.txt"), "b\n").unwrap();
    scene.server.reply(editing("a.txt", "um\n", "UM\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    fs::write(scene.project().join("a.txt"), "um\nDOIS\n").unwrap();
    scene.env.runtime.archive_thread(thread).await.unwrap();
    scene.env.runtime.unarchive_thread(thread).await.unwrap();

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(
        matches!(
            &report.pieces[0].outcome,
            PieceOutcome::Timeline { both, .. } if both == &[PathBuf::from("a.txt")]
        ),
        "{report:?}"
    );
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "UM\nDOIS\n"
    );
}

/// O script que grava a entrada do hook num arquivo.
fn recording(file: &Path) -> String {
    format!("cat > '{}'", file.display())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prepare_and_the_worktree_hooks_run_after_the_copy_and_on_the_archive() {
    let scene = Scene::new(isolated()).await;
    let created = scene.env.dir.path().join("criado.json");
    let removed = scene.env.dir.path().join("removido.json");
    let hooks = json!({
        "WorktreeCreate": [{ "hooks": [{ "type": "command", "command": recording(&created) }] }],
        "WorktreeRemove": [{ "hooks": [{ "type": "command", "command": recording(&removed) }] }],
    });
    let mut settings = isolated();
    settings["hooks"] = hooks;
    fs::write(
        scene.env.runtime.instance().settings(),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    let prepare = scene.project().join(".trama/prepare");
    fs::create_dir_all(prepare.parent().unwrap()).unwrap();
    fs::write(&prepare, "#!/bin/sh\npwd > preparado.txt\n").unwrap();
    fs::set_permissions(&prepare, fs::Permissions::from_mode(0o755)).unwrap();
    scene.server.reply(done());

    let (thread, _) = scene.run(Prompt::text("oi")).await;

    let copy = scene.copy(thread).await;
    let prepared = fs::read_to_string(copy.join("preparado.txt")).unwrap();
    assert_eq!(Path::new(prepared.trim()), copy);
    let input: Value = serde_json::from_slice(&fs::read(&created).unwrap()).unwrap();
    assert_eq!(input["hook_event_name"], "WorktreeCreate");
    assert_eq!(input["worktree_path"], copy.display().to_string());

    scene.env.runtime.archive_thread(thread).await.unwrap();

    let input: Value = serde_json::from_slice(&fs::read(&removed).unwrap()).unwrap();
    assert_eq!(input["worktree_path"], copy.display().to_string());
    assert!(!copy.exists(), "arquivar apaga a pasta");
    assert!(
        scene
            .env
            .runtime
            .thread_isolation(thread)
            .await
            .unwrap()
            .unwrap()
            .removed_at
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_create_hook_that_fails_keeps_the_thread_local() {
    let mut settings = isolated();
    settings["hooks"] = json!({
        "WorktreeCreate": [{ "hooks": [{ "type": "command", "command": "echo não >&2; exit 1" }] }],
    });
    let scene = Scene::new(settings).await;
    repository(&scene.project());
    scene.server.reply(done());

    let (thread, events) = scene.run(Prompt::text("oi")).await;

    assert!(
        scene
            .env
            .runtime
            .thread_isolation(thread)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        notices(&events)
            .iter()
            .any(|notice| notice.contains("WorktreeCreate")),
        "{events:?}"
    );
    let branches = git(&scene.project(), &["branch", "--list", "trama/*"]);
    assert!(branches.trim().is_empty(), "a branch saiu: {branches}");
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_keeps_the_unmerged_work_and_deleting_it_asks_for_discard() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;

    let notices = scene.env.runtime.archive_thread(thread).await.unwrap();

    assert!(!copy.exists());
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("viraram um commit")),
        "{notices:?}"
    );
    let branch = git(&scene.project(), &["branch", "--list", "trama/*"]);
    assert!(!branch.trim().is_empty(), "a branch guarda o trabalho");

    let refused = scene.env.runtime.delete_thread(thread).await;

    let Err(RuntimeError::UnmergedWork { lost, .. }) = refused else {
        panic!("apagar com trabalho não mesclado pede --discard: {refused:?}");
    };
    assert!(lost[0].contains("commit(s) na branch"), "{lost:?}");

    scene
        .env
        .runtime
        .delete_thread_with(thread, true)
        .await
        .unwrap();

    let branch = git(&scene.project(), &["branch", "--list", "trama/*"]);
    assert!(
        branch.trim().is_empty(),
        "o --discard apaga a branch: {branch}"
    );
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "um\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prune_leaves_the_copy_of_a_live_fork_even_when_it_is_idle() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("oi")).await;
    let fork = scene
        .env
        .runtime
        .fork_thread(origin, None)
        .await
        .unwrap()
        .id;
    let copy = scene.copy(fork).await;
    assert!(copy.exists());
    scene.env.clock.advance(15 * 24 * 60 * 60 * 1000);

    let pruned = scene.env.runtime.prune_checkouts(true).await.unwrap();

    assert!(
        pruned.iter().all(|pruned| pruned.thread != fork),
        "the fork stays isolated: {pruned:?}"
    );
    assert!(
        pruned
            .iter()
            .any(|pruned| pruned.thread == origin && pruned.removed)
    );
    assert!(copy.exists());
    assert!(
        scene
            .env
            .runtime
            .thread_isolation(fork)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_shows_each_copy_and_the_prune_removes_the_idle_ones_without_losing_work() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(done());
    let (quiet, _) = scene.run(Prompt::text("oi")).await;
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (busy, _) = scene.run(Prompt::text("mude")).await;

    let listed = scene.env.runtime.isolated_checkouts().await.unwrap();

    assert_eq!(listed.len(), 2);
    let of = |thread| {
        listed
            .iter()
            .find(|listing| listing.thread == thread)
            .unwrap()
    };
    assert!(of(quiet).size > 0);
    assert!(of(quiet).unmerged.is_empty());
    assert!(!of(busy).unmerged.is_empty());
    assert!(of(busy).last_turn.is_some());

    let fresh = scene.env.runtime.prune_checkouts(false).await.unwrap();
    assert!(fresh.is_empty(), "nada está fora de uso: {fresh:?}");
    scene.env.clock.advance(15 * 24 * 60 * 60 * 1000);

    let pruned = scene.env.runtime.prune_checkouts(false).await.unwrap();

    let removed: Vec<ThreadId> = pruned
        .iter()
        .filter(|p| p.removed)
        .map(|p| p.thread)
        .collect();
    assert_eq!(removed, [quiet]);
    assert!(!scene.copy(busy).await.as_os_str().is_empty());
    assert!(
        scene.copy(busy).await.exists(),
        "o trabalho não mesclado fica sem --discard"
    );

    let pruned = scene.env.runtime.prune_checkouts(true).await.unwrap();

    assert_eq!(pruned.len(), 1);
    assert!(pruned[0].removed);
    assert!(
        scene
            .env
            .runtime
            .isolated_checkouts()
            .await
            .unwrap()
            .is_empty()
    );
    scene.server.reply(done());
    let handle = scene
        .env
        .runtime
        .prompt_thread(busy, Prompt::text("e agora"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    let sent = scene.requests().last().unwrap().to_string();
    assert!(
        sent.contains("no longer works in an isolated checkout"),
        "{sent}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_little_disk_the_new_thread_stays_local_with_a_notice() {
    let machine = FakeMachine::default();
    machine.set(MachineSample {
        disk_free_gib: Some(5.0),
        ..MachineSample::default()
    });
    let scene = Scene::with(isolated(), machine).await;
    scene.server.reply(done());

    let (thread, events) = scene.run(Prompt::text("oi")).await;

    assert!(
        scene
            .env
            .runtime
            .thread_isolation(thread)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        notices(&events)
            .iter()
            .any(|notice| notice.contains("5.0 GiB livres")),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_cites_a_remote_environment_stays_isolated_and_is_told_the_remote_is_not() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::install(dir.path());
    let path = fakes.path().into_string().unwrap();
    let env = Env::with(&server, |options| {
        options
            .with_env_vars([("PATH".to_owned(), path)])
            .with_remote_binaries(fakes::remote_binaries())
    })
    .await;
    let mut settings = isolated();
    settings["environments"] = json!({ "vps": { "kind": "ssh", "destination": "ana@vps" } });
    fs::write(
        env.runtime.instance().settings(),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let remote = fakes.remote_home().join("app");
    fs::create_dir_all(&remote).unwrap();
    let vps = "vps".parse::<EnvironmentName>().unwrap();
    let key = HostKey::from_line(&format!("x {HOST_KEY}")).unwrap();
    env.runtime
        .accept_host_key(env.project(), &vps, &key)
        .await
        .unwrap();
    env.runtime
        .set_environment_path(env.project(), &vps, &remote.display().to_string())
        .await
        .unwrap();
    server.reply(done());

    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("rode em @vps").with_checkout(CheckoutMode::Isolated),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    let isolation = env
        .runtime
        .thread_isolation(thread)
        .await
        .unwrap()
        .expect("a thread continua isolada com um ambiente remoto citado (K14)");
    assert!(isolation.is_live());
    let request = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/messages")
        .rfind(|request| !common::server::is_title_request(request))
        .unwrap()
        .json()
        .to_string();
    assert!(request.contains("<isolated-checkout>"), "{request}");
    assert!(
        request.contains("a remote environment is not isolated"),
        "{request}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn in_local_the_thread_works_in_the_folder_as_before() {
    let scene = Scene::new(json!({})).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());

    let (thread, events) = scene.run(Prompt::text("mude")).await;

    assert!(
        scene
            .env
            .runtime
            .thread_isolation(thread)
            .await
            .unwrap()
            .is_none()
    );
    assert!(notices(&events).is_empty());
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "dois\n"
    );
    assert!(
        !scene.requests()[0]
            .to_string()
            .contains("isolated-checkout")
    );
    assert!(!scene.env.instance().join("checkouts").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mode_of_the_prompt_beats_the_setting_and_continue_finds_the_isolated_thread() {
    let scene = Scene::new(json!({})).await;
    scene.server.reply(done());

    let (thread, _) = scene
        .run(Prompt::text("oi").with_checkout(CheckoutMode::Isolated))
        .await;

    scene.copy(thread).await;
    let opened = scene
        .env
        .runtime
        .open_workspace(scene.project())
        .await
        .unwrap();
    let last = scene
        .env
        .runtime
        .last_thread(&opened.opened.checkout)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(last.id, thread);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_thread_can_be_isolated_later_but_not_twice() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;

    let isolated = scene.env.runtime.isolate_thread(thread).await.unwrap();

    let copy = isolated.isolation.unwrap().root;
    assert!(copy.join(".git").is_file());
    let again = scene.env.runtime.isolate_thread(thread).await;
    assert!(
        matches!(again, Err(RuntimeError::IsolationRefused { .. })),
        "{again:?}"
    );
    scene.server.reply(tool_call(
        "terminal",
        &json!({ "command": "pwd > onde.txt" }),
    ));
    scene.server.reply(done());
    let handle = scene
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("onde"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    assert!(copy.join("onde.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn beside_puts_the_copy_next_to_the_repository() {
    let scene = Scene::new(json!({ "workspace": {
        "new_thread_checkout": "isolated",
        "isolated_checkout_dir": "beside",
    } }))
    .await;
    repository(&scene.project());
    scene.server.reply(done());

    let (thread, _) = scene.run(Prompt::text("oi")).await;

    let copy = scene.copy(thread).await;
    assert_eq!(
        copy.parent().unwrap(),
        scene.project().with_file_name("projeto-wt")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_starting_branch_changes_where_the_worktree_starts() {
    let scene = Scene::new(json!({
        "workspace": { "new_thread_checkout": "isolated" },
        "git": { "starting_branch": { ".": "integracao" } },
    }))
    .await;
    repository(&scene.project());
    git(&scene.project(), &["branch", "integracao"]);
    fs::write(scene.project().join("a.txt"), "depois\n").unwrap();
    git(&scene.project(), &["commit", "-q", "-am", "depois"]);
    scene.server.reply(done());

    let (thread, _) = scene.run(Prompt::text("oi")).await;

    let copy = scene.copy(thread).await;
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "um\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_virtual_workspace_gets_a_copy_per_member_and_merges_member_by_member() {
    let scene = Scene::new(isolated()).await;
    let base = fs::canonicalize(scene.env.dir.path()).unwrap();
    let trama = base.join("Projects/trama");
    repository(&trama);
    let api = base.join("work/api");
    fs::create_dir_all(&api).unwrap();
    fs::write(api.join("b.txt"), "b\n").unwrap();
    let created = scene
        .env
        .runtime
        .create_virtual_workspace(
            "tudo",
            &[
                ("trama".to_owned(), trama.clone()),
                ("api".to_owned(), api.clone()),
            ],
        )
        .await
        .unwrap();
    let opened = scene.env.runtime.open_workspace(&trama).await.unwrap();
    let _ = created;
    scene.server.reply(editing("api/b.txt", "b\n", "B\n"));
    scene.server.reply(done());

    let handle = scene
        .env
        .runtime
        .start_thread_with_primary(
            opened.virtual_root.unwrap(),
            Some(opened.opened.checkout.id),
            Prompt::text("mude"),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    let copy = scene.copy(thread).await;
    assert_eq!(copy, scene.own(thread));
    assert!(copy.join("trama/.git").is_file());
    assert_eq!(fs::read_to_string(copy.join("api/b.txt")).unwrap(), "B\n");
    assert_eq!(fs::read_to_string(api.join("b.txt")).unwrap(), "b\n");

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert_eq!(report.pieces.len(), 2);
    assert_eq!(fs::read_to_string(api.join("b.txt")).unwrap(), "B\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn beside_a_workspace_the_copy_goes_to_its_hidden_folder_and_so_does_an_inner_repository() {
    let scene = Scene::new(json!({ "workspace": {
        "new_thread_checkout": "isolated",
        "isolated_checkout_dir": "beside",
    } }))
    .await;
    fs::write(scene.project().join("notas.txt"), "raiz\n").unwrap();
    repository(&scene.project().join("api"));
    scene.server.reply(done());
    scene.server.reply(tool_call(
        "terminal",
        &json!({ "command": "pwd > onde.txt" }),
    ));
    scene.server.reply(done());

    let (root_thread, _) = scene.run(Prompt::text("oi")).await;
    let api = scene
        .env
        .runtime
        .open_workspace(scene.project().join("api"))
        .await
        .unwrap()
        .opened
        .checkout
        .id;
    let handle = scene
        .env
        .runtime
        .start_thread(api, Prompt::text("oi"))
        .await
        .unwrap();
    let api_thread = handle.thread();
    finish(handle).await;

    let hidden = scene.project().join(".trama-wt");
    let root_copy = scene.copy(root_thread).await;
    assert_eq!(root_copy.parent().unwrap(), hidden);
    assert_eq!(
        fs::read_to_string(root_copy.join("notas.txt")).unwrap(),
        "raiz\n"
    );
    let api_copy = scene.copy(api_thread).await;
    assert!(api_copy.starts_with(&hidden), "{}", api_copy.display());
    assert!(api_copy.ends_with("api"));
    assert!(api_copy.join(".git").is_file());
    assert!(
        api_copy.join("onde.txt").is_file(),
        "o terminal da thread do repositório interno roda no worktree dela"
    );

    // Uma thread local na raiz não enxerga as cópias da pasta oculta nas buscas (K10).
    scene.server.reply(tool_call(
        "grep",
        &json!({ "pattern": "raiz|um", "path": "." }),
    ));
    scene.server.reply(done());
    scene
        .run(Prompt::text("procure").with_checkout(CheckoutMode::Local))
        .await;
    let requests = scene.requests();
    let result = requests.last().unwrap().to_string();
    assert!(result.contains("notas.txt"), "{result}");
    assert!(result.contains("api/a.txt"), "{result}");
    assert!(!result.contains(".trama-wt"), "{result}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prepare_that_fails_only_warns_and_the_branch_skips_a_name_in_use() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    let prepare = scene.project().join(".agents/prepare");
    fs::create_dir_all(prepare.parent().unwrap()).unwrap();
    fs::write(&prepare, "#!/bin/sh\necho sem build >&2\nexit 3\n").unwrap();
    fs::set_permissions(&prepare, fs::Permissions::from_mode(0o755)).unwrap();
    git(&scene.project(), &["add", ".agents/prepare"]);
    git(&scene.project(), &["commit", "-q", "-m", "prepare"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;
    let short = &thread.to_string()[..8];
    git(
        &scene.project(),
        &["branch", &format!("trama/thread-{short}")],
    );

    let isolated = scene.env.runtime.isolate_thread(thread).await.unwrap();

    assert!(
        isolated.notices.iter().any(|notice| {
            notice.contains("o prepare do checkout isolado falhou") && notice.contains("sem build")
        }),
        "{:?}",
        isolated.notices
    );
    let copy = isolated.isolation.unwrap().root;
    let branch = git(&copy, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(branch.trim(), format!("trama/thread-{short}-2"));
}

#[tokio::test(flavor = "multi_thread")]
async fn uncommitted_changes_count_as_unmerged_and_a_remove_hook_can_stop_the_archive() {
    let mut settings = isolated();
    settings["hooks"] = json!({
        "WorktreeRemove": [{ "hooks": [{ "type": "command", "command": "echo fica >&2; exit 1" }] }],
    });
    let scene = Scene::new(settings).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;

    let refused = scene.env.runtime.delete_thread(thread).await;
    let archived = scene.env.runtime.archive_thread(thread).await;

    let Err(RuntimeError::UnmergedWork { lost, .. }) = refused else {
        panic!("{refused:?}");
    };
    assert!(lost[0].contains("mudança não commitada"), "{lost:?}");
    assert!(
        matches!(&archived, Err(RuntimeError::IsolationRefused { reason, .. })
            if reason.contains("WorktreeRemove")),
        "{archived:?}"
    );
    assert!(copy.exists(), "o hook que recusa deixa a pasta");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delete_confirmed_for_a_list_that_changed_deletes_nothing_and_shows_the_new_list() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;
    let Err(RuntimeError::UnmergedWork { lost, seal, .. }) =
        scene.env.runtime.delete_thread(thread).await
    else {
        panic!("the copy has unmerged work");
    };

    // The same count of changed files, with other content: the list reads the same, but the
    // person did not see this work.
    let path = copy.join("a.txt");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, "tres\n").unwrap();
    fs::File::open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    let changed = scene.env.runtime.delete_thread_seen(thread, seal).await;

    let Err(RuntimeError::UnmergedWork {
        lost: again,
        seal: shown,
        ..
    }) = changed
    else {
        panic!("a changed list deletes nothing: {changed:?}");
    };
    assert_eq!(again, lost);
    assert_ne!(shown, seal);
    assert!(copy.exists());
    assert!(scene.env.other_connection().thread(thread).is_ok());

    fs::write(&path, "oito\n").unwrap();
    git(&copy, &["add", "a.txt"]);
    fs::write(&path, "tres\n").unwrap();
    let status = git(&copy, &["status", "--porcelain"]);
    let Err(RuntimeError::UnmergedWork { seal: staged, .. }) =
        scene.env.runtime.delete_thread_seen(thread, shown).await
    else {
        panic!("staging an edit changes the work being discarded");
    };
    fs::write(&path, "seis\n").unwrap();
    git(&copy, &["add", "a.txt"]);
    fs::write(&path, "tres\n").unwrap();
    assert_eq!(git(&copy, &["status", "--porcelain"]), status);
    let Err(RuntimeError::UnmergedWork { seal: shown, .. }) =
        scene.env.runtime.delete_thread_seen(thread, staged).await
    else {
        panic!("an edit to the index alone changes the work being discarded");
    };

    fs::write(copy.join("b.txt"), "novo\n").unwrap();
    let grown = scene.env.runtime.delete_thread_seen(thread, shown).await;

    let Err(RuntimeError::UnmergedWork {
        lost: listed,
        seal: last,
        ..
    }) = grown
    else {
        panic!("{grown:?}");
    };
    assert!(listed[0].contains("2 arquivo(s)"), "{listed:?}");
    assert!(copy.exists());

    scene
        .env
        .runtime
        .delete_thread_seen(thread, last)
        .await
        .unwrap();
    assert!(!copy.exists());
    assert!(scene.env.other_connection().thread(thread).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remove_hook_that_creates_work_requires_a_new_confirmation() {
    let mut settings = isolated();
    settings["hooks"] = json!({
        "WorktreeRemove": [{ "hooks": [{ "type": "command", "command": "echo hook > hook.txt" }] }],
    });
    let scene = Scene::new(settings).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;
    let copy = scene.copy(thread).await;

    let deletion = scene.env.runtime.delete_thread(thread).await;
    let Err(RuntimeError::UnmergedWork { lost, seal, .. }) = deletion else {
        panic!("{deletion:?}");
    };
    assert!(lost[0].contains("1 arquivo(s)"));
    assert_eq!(fs::read_to_string(copy.join("hook.txt")).unwrap(), "hook\n");
    scene
        .env
        .runtime
        .delete_thread_seen(thread, seal)
        .await
        .unwrap();
    assert!(!copy.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn work_merged_after_the_confirmation_requires_a_new_delete() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;
    let Err(RuntimeError::UnmergedWork { seal, .. }) =
        scene.env.runtime.delete_thread(thread).await
    else {
        panic!("the copy has unmerged work");
    };

    fs::write(copy.join("a.txt"), "um\n").unwrap();
    let result = scene.env.runtime.delete_thread_seen(thread, seal).await;
    assert!(matches!(result, Err(RuntimeError::UnmergedWork { lost, .. }) if lost.is_empty()));
    assert!(copy.exists());
    scene.env.runtime.delete_thread(thread).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merge_tool_reports_an_incomplete_merge_as_an_error_to_the_agent() {
    let mut settings = isolated();
    settings["permissions"] = json!({ "allow": ["merge_checkout"] });
    let scene = Scene::new(settings).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(tool_call("merge_checkout", &json!({})));
    scene.server.reply(done());

    scene.run(Prompt::text("mude e mescle")).await;

    let sent = scene.requests()[2].to_string();
    assert!(
        sent.contains("not merged: the worktree has uncommitted changes"),
        "{sent}"
    );
    assert!(sent.contains(r#""is_error":true"#), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prune_removes_the_copy_of_an_archived_thread() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;
    let copy = scene.copy(thread).await;
    let mut other = scene.env.other_connection();
    let version = other.thread(thread).unwrap().mutation_version;
    other.set_archived(thread, true, version).unwrap();

    let pruned = scene.env.runtime.prune_checkouts(false).await.unwrap();

    assert_eq!(pruned.len(), 1);
    assert_eq!(pruned[0].reason, "a thread está arquivada");
    assert!(pruned[0].removed);
    assert!(!copy.exists());
}

/// Quantas vezes o bloco `<isolated-checkout>` aparece no request.
fn isolation_blocks(body: &Value) -> usize {
    body.to_string().matches("<isolated-checkout>").count()
}

#[tokio::test(flavor = "multi_thread")]
async fn isolating_later_keeps_the_cache_prefix_and_the_block_comes_back_after_a_compaction() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;
    scene.env.runtime.isolate_thread(thread).await.unwrap();
    scene.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &tool_use_block(1, "toolu_1", "read_file", &json!({ "path": "a.txt" }))
            + &message_end("tool_use", 5),
    ));
    scene.server.reply(done());

    let handle = scene
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("de novo"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    let requests = scene.requests();
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert_eq!(
        system_text(&requests[0]),
        system_text(&requests[1]),
        "isolar a thread não muda o system prompt (ADR 0007)"
    );
    assert_eq!(
        requests[0]["tools"], requests[1]["tools"],
        "a merge_checkout fica na lista antes e depois de isolar"
    );
    let (before, after) = (without_cache(&requests[0]), without_cache(&requests[1]));
    assert_eq!(
        after[..before.len()],
        before[..],
        "o prefixo do cache fica igual"
    );
    let counts: Vec<usize> = requests.iter().map(isolation_blocks).collect();
    assert_eq!(
        counts,
        [0, 1, 1],
        "o bloco chega na mudança e volta depois da compactação"
    );
    // O caminho do checkout vai num bloco de estado (K40): o da pasta no primeiro turno, o da
    // cópia quando a thread é isolada e de novo depois da compactação.
    let copy = scene.copy(thread).await;
    let paths: Vec<Vec<String>> = requests.iter().map(checkout_paths).collect();
    let project = format!("checkout at {}.", scene.project().display());
    let copied = format!("checkout at {}.", copy.display());
    assert_eq!(paths[0].len(), 1, "{:?}", paths[0]);
    assert!(paths[0][0].contains(&project), "{:?}", paths[0]);
    assert_eq!(paths[1].len(), 2, "{:?}", paths[1]);
    assert!(paths[1][1].contains(&copied), "{:?}", paths[1]);
    assert_eq!(
        paths[2].len(),
        1,
        "o marcador tirou os de antes: {:?}",
        paths[2]
    );
    assert!(paths[2][0].contains(&copied), "{:?}", paths[2]);
}

/// Os blocos `<checkout-path>` do request, na ordem.
fn checkout_paths(body: &Value) -> Vec<String> {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| common::is_checkout_path(message))
        .map(|message| message["content"][0]["text"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_merge_tool_of_a_local_thread_refuses_without_asking() {
    let scene = Scene::new(json!({})).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(tool_call("merge_checkout", &json!({})));
    scene.server.reply(done());

    let (_, events) = scene.run(Prompt::text("mescle")).await;

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::Confirmation(_))),
        "{events:?}"
    );
    let requests = scene.requests();
    let result = requests.last().unwrap().to_string();
    assert!(
        result.contains("does not work in an isolated checkout"),
        "{result}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prune_and_the_delete_leave_the_copy_of_a_thread_with_a_turn_working_in_it() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;
    let copy = scene.copy(thread).await;
    let mut other = scene.env.other_connection();
    let version = other.thread(thread).unwrap().mutation_version;
    let (turn, _) = other
        .submit_prompt(
            thread,
            common::text_blocks("trabalhe"),
            trama_core::ModelRef::new("anthropic", "claude-opus-5-5"),
            version,
        )
        .unwrap()
        .turn()
        .unwrap();
    other
        .claim_turn(
            turn.id,
            trama_core::LeaseOwnerId::new(),
            std::time::Duration::from_secs(30),
        )
        .unwrap();
    // Arquivada por outro processo depois de o turno abrir: a cópia parece fora de uso.
    let version = other.thread(thread).unwrap().mutation_version;
    other.set_archived(thread, true, version).unwrap();

    let pruned = scene.env.runtime.prune_checkouts(true).await.unwrap();
    let deleted = scene.env.runtime.delete_thread_with(thread, true).await;

    assert_eq!(pruned.len(), 1, "{pruned:?}");
    assert!(!pruned[0].removed, "o turno aberto trabalha na cópia");
    assert!(
        matches!(
            deleted,
            Err(RuntimeError::Db(trama_db::DbError::ThreadRunning { .. }))
        ),
        "{deleted:?}"
    );
    assert!(copy.join("a.txt").is_file());
    let isolation = scene.env.runtime.thread_isolation(thread).await.unwrap();
    assert!(isolation.is_some_and(|isolation| isolation.is_live()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prepare_past_its_timeout_is_killed_with_a_notice_and_the_copy_stays() {
    // Loose enough for the shell to fork the grandchild on a loaded machine before the kill.
    let scene = Scene::new(json!({ "workspace": { "prepare_timeout_secs": 5 } })).await;
    repository(&scene.project());
    let prepare = scene.project().join(".trama/prepare");
    fs::create_dir_all(prepare.parent().unwrap()).unwrap();
    // O prepare deixa um neto rodando, sem `exec`, que segura o stderr.
    let pid_file = scene.env.dir.path().join("neto.pid");
    fs::write(
        &prepare,
        format!(
            "#!/bin/sh\nsleep 299 &\necho $! > {}\nsleep 299\n",
            pid_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&prepare, fs::Permissions::from_mode(0o755)).unwrap();
    git(&scene.project(), &["add", ".trama/prepare"]);
    git(&scene.project(), &["commit", "-q", "-m", "prepare"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;

    let isolated = scene.env.runtime.isolate_thread(thread).await.unwrap();

    assert!(
        isolated
            .notices
            .iter()
            .any(|notice| notice.contains("passou de 5 s e foi interrompido")),
        "{:?}",
        isolated.notices
    );
    assert!(
        isolated.isolation.is_some(),
        "o prepare interrompido só avisa"
    );
    let pid = fs::read_to_string(&pid_file).unwrap();
    let alive = || {
        Command::new("kill")
            .args(["-0", pid.trim()])
            .status()
            .unwrap()
            .success()
    };
    // O grupo recebe o SIGKILL antes de o aviso sair; o prazo só limita a espera do fim.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!alive(), "o neto do prepare morreu com o grupo");
}

#[tokio::test(flavor = "multi_thread")]
async fn isolating_again_merges_only_the_pieces_of_the_new_copy() {
    let scene = Scene::new(json!({})).await;
    let base = fs::canonicalize(scene.env.dir.path()).unwrap();
    let trama = base.join("Projects/trama");
    repository(&trama);
    let api = base.join("work/api");
    fs::create_dir_all(&api).unwrap();
    fs::write(api.join("b.txt"), "b\n").unwrap();
    let created = scene
        .env
        .runtime
        .create_virtual_workspace(
            "tudo",
            &[
                ("trama".to_owned(), trama.clone()),
                ("api".to_owned(), api.clone()),
            ],
        )
        .await
        .unwrap();
    let opened = scene.env.runtime.open_workspace(&trama).await.unwrap();
    scene.server.reply(done());
    let handle = scene
        .env
        .runtime
        .start_thread_with_primary(
            opened.virtual_root.unwrap(),
            Some(opened.opened.checkout.id),
            Prompt::text("oi"),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    let first = scene.env.runtime.isolate_thread(thread).await.unwrap();
    assert_eq!(first.isolation.unwrap().pieces.len(), 2);
    scene.env.runtime.archive_thread(thread).await.unwrap();
    fs::write(
        &created.settings,
        json!({ "workspace": { "members": { "trama": trama.display().to_string() } } }).to_string(),
    )
    .unwrap();
    scene.env.runtime.open_workspace(&trama).await.unwrap();

    let again = scene.env.runtime.isolate_thread(thread).await.unwrap();
    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    let live: Vec<&str> = again
        .isolation
        .as_ref()
        .unwrap()
        .pieces
        .iter()
        .filter(|piece| piece.removed_at.is_none())
        .map(|piece| piece.label.as_str())
        .collect();
    assert_eq!(live, ["trama"]);
    let merged: Vec<&str> = report
        .pieces
        .iter()
        .map(|piece| piece.label.as_str())
        .collect();
    assert_eq!(
        merged,
        ["trama"],
        "a peça recolhida da cópia de antes fica de fora"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_of_the_env_file_at_the_start_of_the_prompt_never_names_the_branch() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    fs::write(
        scene.project().join(".env"),
        "API_TOKEN=tok_segredo_9f8e7d6c5b4a\n",
    )
    .unwrap();
    scene.server.reply(done());

    let (thread, _) = scene
        .run(Prompt::text("tok_segredo_9f8e7d6c5b4a quebrou"))
        .await;

    let copy = scene.copy(thread).await;
    let branch = git(&copy, &["symbolic-ref", "--short", "HEAD"]);
    assert!(!branch.contains("segredo"), "{branch}");
    assert!(!copy.display().to_string().contains("segredo"));
    assert!(branch.trim().starts_with("trama/redacted"), "{branch}");
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_a_thread_with_a_turn_working_in_its_copy_is_refused_and_keeps_it() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;
    let copy = scene.copy(thread).await;
    let mut other = scene.env.other_connection();
    let version = other.thread(thread).unwrap().mutation_version;
    let (turn, _) = other
        .submit_prompt(
            thread,
            common::text_blocks("trabalhe"),
            trama_core::ModelRef::new("anthropic", "claude-opus-5-5"),
            version,
        )
        .unwrap()
        .turn()
        .unwrap();
    other
        .claim_turn(
            turn.id,
            trama_core::LeaseOwnerId::new(),
            std::time::Duration::from_secs(30),
        )
        .unwrap();

    let archived = scene.env.runtime.archive_thread(thread).await;

    assert!(
        matches!(
            archived,
            Err(RuntimeError::Db(trama_db::DbError::ThreadRunning { .. }))
        ),
        "{archived:?}"
    );
    assert!(copy.join("a.txt").is_file());
    assert!(
        !scene
            .env
            .other_connection()
            .thread(thread)
            .unwrap()
            .archived
    );
}

/// Whether the runtime lists the thread among the archived ones.
async fn archived(scene: &Scene, thread: ThreadId) -> bool {
    let (_, archived) = scene
        .env
        .runtime
        .instance_threads_with_archive()
        .await
        .unwrap();
    archived
        .projects
        .iter()
        .flat_map(|project| &project.threads)
        .chain(&archived.threads)
        .any(|summary| summary.thread.id == thread)
}

#[tokio::test(flavor = "multi_thread")]
async fn unarchiving_mounts_the_worktree_again_on_the_branch_that_kept_the_work() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;
    let recorded = scene
        .env
        .runtime
        .file_before_last_turn(thread, copy.join("a.txt"))
        .await
        .unwrap()
        .expect("the isolated Git worktree's turn recorded no version");
    assert_eq!(
        recorded.content,
        Some(trama_runtime::FileContent::Text("um\n".to_owned()))
    );
    let before = scene.env.runtime.thread_isolation(thread).await.unwrap();
    let branch = before.unwrap().pieces[0].branch.clone().unwrap();
    scene.env.runtime.archive_thread(thread).await.unwrap();
    assert!(!copy.exists());
    let mut events = scene.env.runtime.subscribe();

    let notices = scene.env.runtime.unarchive_thread(thread).await.unwrap();

    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("checkout isolado em")),
        "{notices:?}"
    );
    assert!(!archived(&scene, thread).await);
    let again = scene
        .env
        .runtime
        .thread_isolation(thread)
        .await
        .unwrap()
        .unwrap();
    assert!(again.is_live());
    assert_eq!(again.root, copy);
    let restored = scene
        .env
        .runtime
        .file_before_last_turn(thread, copy.join("a.txt"))
        .await
        .unwrap();
    assert_eq!(restored, Some(recorded));
    assert_eq!(again.pieces[0].branch.as_deref(), Some(branch.as_str()));
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "dois\n");
    assert_eq!(
        git(&copy, &["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        branch
    );
    let unarchived = trama_runtime::InstanceEvent::ThreadUnarchived { thread };
    while events.recv().await.unwrap() != unarchived {}

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(!report.incomplete(), "{report:?}");
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "dois\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_git_unarchiving_mounts_the_timeline_that_kept_the_edits() {
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "um\n").unwrap();
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;
    scene.env.runtime.archive_thread(thread).await.unwrap();
    assert!(!copy.exists());

    scene.env.runtime.unarchive_thread(thread).await.unwrap();

    assert_eq!(scene.copy(thread).await, copy);
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "dois\n");
    let report = scene.env.runtime.merge_thread(thread).await.unwrap();
    assert!(!report.incomplete(), "{report:?}");
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "dois\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn work_already_merged_comes_back_in_a_new_copy_of_the_original_folder() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;
    git(&copy, &["commit", "-qam", "dois"]);
    scene.env.runtime.merge_thread(thread).await.unwrap();
    scene.env.runtime.archive_thread(thread).await.unwrap();
    let left = git(&scene.project(), &["branch", "--list", "trama/*"]);
    assert!(left.trim().is_empty(), "the merged branch went: {left}");

    scene.env.runtime.unarchive_thread(thread).await.unwrap();

    let again = scene
        .env
        .runtime
        .thread_isolation(thread)
        .await
        .unwrap()
        .unwrap();
    assert!(again.is_live());
    assert_eq!(
        fs::read_to_string(again.root.join("a.txt")).unwrap(),
        "dois\n"
    );
    assert!(again.pieces[0].branch.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remount_that_fails_leaves_the_thread_local_and_keeps_the_branch() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;
    scene.env.runtime.archive_thread(thread).await.unwrap();
    fs::create_dir_all(&copy).unwrap();
    fs::write(copy.join("in-the-way.txt"), "x\n").unwrap();

    let notices = scene.env.runtime.unarchive_thread(thread).await.unwrap();

    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("The thread stays in local.")),
        "{notices:?}"
    );
    assert!(!archived(&scene, thread).await);
    assert_eq!(
        fs::read_to_string(copy.join("in-the-way.txt")).unwrap(),
        "x\n"
    );
    let isolation = scene.env.runtime.thread_isolation(thread).await.unwrap();
    assert!(!isolation.unwrap().is_live());
    let branch = git(&scene.project(), &["branch", "--list", "trama/*"]);
    assert!(!branch.trim().is_empty(), "the branch keeps the work");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_runtime_cannot_unarchive_while_the_first_mounts_the_copy() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("mude")).await;
    let copy = scene.copy(thread).await;
    scene.env.runtime.archive_thread(thread).await.unwrap();

    let ready = scene.env.dir.path().join("remount-ready");
    let release = scene.env.dir.path().join("remount-release");
    let mut settings = isolated();
    settings["hooks"] = json!({
        "WorktreeCreate": [{ "hooks": [{ "type": "command", "command": format!(
            "touch '{}'; while [ ! -f '{}' ]; do sleep 0.05; done",
            ready.display(), release.display()
        ) }] }],
    });
    fs::write(
        scene.env.runtime.instance().settings(),
        settings.to_string(),
    )
    .unwrap();
    let other = scene
        .env
        .other_runtime(&scene.server, |options| {
            options.with_machine_sampler(FakeMachine::default())
        })
        .await;
    let runtime = scene.env.runtime.clone();
    let first = tokio::spawn(async move { runtime.unarchive_thread(thread).await });
    let ready = tokio::time::timeout(common::PATIENCE, async {
        while !ready.is_file() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    let second = other.unarchive_thread(thread).await;
    let still_archived = archived(&scene, thread).await;
    fs::write(release, "continue").unwrap();

    ready.expect("the first remount did not reach its hook");
    assert!(
        matches!(second, Err(RuntimeError::IsolationRefused { .. })),
        "{second:?}"
    );
    assert!(still_archived);
    first.await.unwrap().unwrap();
    assert!(!archived(&scene, thread).await);
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "dois\n");
    assert!(other.unarchive_thread(thread).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn unarchiving_a_local_thread_only_brings_it_back() {
    let scene = Scene::new(json!({})).await;
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("oi")).await;
    scene.env.runtime.archive_thread(thread).await.unwrap();
    assert!(archived(&scene, thread).await);

    let notices = scene.env.runtime.unarchive_thread(thread).await.unwrap();
    let again = scene.env.runtime.unarchive_thread(thread).await.unwrap();

    assert!(notices.is_empty(), "{notices:?}");
    assert!(again.is_empty(), "{again:?}");
    assert!(!archived(&scene, thread).await);
    assert!(
        scene
            .env
            .runtime
            .thread_isolation(thread)
            .await
            .unwrap()
            .is_none()
    );
}
