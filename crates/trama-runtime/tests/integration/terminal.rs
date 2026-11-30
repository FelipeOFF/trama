//! O `terminal` pela API do runtime (H12, H13, H22): cada chamada roda o comando com `/bin/sh -c`
//! num PTY novo, no checkout ou no home, e o modelo recebe a saída visível com o desfecho.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, PATIENCE, Reply, TestServer, finish, next, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, StopReason, ThreadId, TurnState};
#[cfg(target_os = "macos")]
use trama_runtime::SANDBOX_SETTING;
use trama_runtime::{MAX_TERMINAL_TIMEOUT_SETTING, Options, Prompt, TurnEvent};

/// O resultado que o modelo recebe de uma chamada.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    content: String,
    is_error: bool,
}

/// Uma conversa numa thread só, com um modelo roteirizado que chama uma tool por turno.
struct Session {
    server: TestServer,
    env: Env,
    thread: Option<ThreadId>,
}

impl Session {
    async fn new() -> Self {
        Self::with(|options| options).await
    }

    async fn with(adjust: impl FnOnce(Options) -> Options) -> Self {
        let server = TestServer::start().await;
        let env = Env::with(&server, adjust).await;
        Self {
            server,
            env,
            thread: None,
        }
    }

    /// O checkout, com o caminho sem symlinks, como o `pwd -P` o mostra.
    fn checkout(&self) -> std::path::PathBuf {
        fs::canonicalize(self.env.project()).unwrap()
    }

    /// Roda um turno na thread da conversa em que o modelo chama `name` com `input`, e devolve o
    /// resultado que o request seguinte leva a ele.
    async fn call(&mut self, name: &str, input: Value) -> Answer {
        self.server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(0, "toolu_1", name, &input)
                + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let handle = match self.thread {
            None => self.env.start("Rode um comando").await,
            Some(thread) => self
                .env
                .runtime
                .prompt_thread(thread, Prompt::text("Rode um comando"))
                .await
                .unwrap()
                .started()
                .unwrap(),
        };
        self.thread = Some(handle.thread());
        let (_, outcome) = finish(handle).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        let request = self.server.requests().last().unwrap().json();
        // Um comando que muda arquivos traz depois o bloco das edições externas (#128).
        let result = &request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .find(|message| message["content"][0]["type"] == "tool_result")
            .unwrap()["content"][0];
        assert_eq!(result["tool_use_id"], "toolu_1");
        Answer {
            content: result["content"].as_str().unwrap().to_owned(),
            is_error: result["is_error"].as_bool().unwrap(),
        }
    }

    async fn terminal(&mut self, input: Value) -> Answer {
        self.call("terminal", input).await
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

/// A descrição do `terminal` que o request oferece ao modelo.
fn terminal_description(request: &Value) -> String {
    let tools = request["tools"].as_array().unwrap();
    let terminal = tools
        .iter()
        .find(|tool| tool["name"] == "terminal")
        .unwrap();
    terminal["description"].as_str().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_runs_in_sh_on_a_new_pty_in_the_checkout() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({
            "command": "pwd -P; test -t 0 && test -t 1 && echo tty; echo $0",
        }))
        .await;

    assert_eq!(
        answer,
        Answer {
            content: format!(
                "{}\ntty\n/bin/sh\nProcess exited with code 0",
                shown(&session.checkout())
            ),
            is_error: false,
        }
    );
    let description = terminal_description(&session.server.requests()[0].json());
    assert!(!description.contains("## Sandbox"), "{description}");
}

#[tokio::test(flavor = "multi_thread")]
async fn home_runs_the_command_in_the_home_folder() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({ "command": "pwd -P", "home": true }))
        .await;

    assert_eq!(
        answer.content,
        format!(
            "{}\nProcess exited with code 0",
            shown(&fs::canonicalize(session.env.home()).unwrap())
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_fails_ends_in_error_with_its_exit_code() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({ "command": "echo quebrou >&2; exit 3" }))
        .await;

    assert_eq!(
        answer,
        Answer {
            content: "quebrou\nProcess exited with code 3".to_owned(),
            is_error: true,
        }
    );
}

/// O que o modelo recebe de um comando que passou do tempo.
fn timed_out(shown: &str, millis: u64) -> Answer {
    Answer {
        content: format!(
            "{shown}Command timed out after {millis} ms and was killed. Its cleanup may not have \
             run, so locks, temporary files or partial changes it left behind can break later \
             commands."
        ),
        is_error: true,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn timeout_ms_kills_the_command_and_keeps_what_it_showed() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({ "command": "echo antes; sleep 600; echo depois", "timeout_ms": 3_000 }))
        .await;

    assert_eq!(answer, timed_out("antes\n", 3_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_maximum_timeout_setting_caps_every_command() {
    let mut session = Session::new().await;
    assert_eq!(MAX_TERMINAL_TIMEOUT_SETTING, "terminal.max_timeout_ms");
    fs::write(
        session.env.runtime.instance().settings(),
        json!({ "terminal": { "max_timeout_ms": 300 } }).to_string(),
    )
    .unwrap();

    let longer = session
        .terminal(json!({ "command": "sleep 30", "timeout_ms": 60_000 }))
        .await;
    let omitted = session.terminal(json!({ "command": "sleep 30" })).await;
    let zero = session
        .terminal(json!({ "command": "sleep 30", "timeout_ms": 0 }))
        .await;
    let shorter = session
        .terminal(json!({ "command": "sleep 30", "timeout_ms": 200 }))
        .await;
    // O comando rápido não pode depender de subir o shell em 300 ms na máquina carregada.
    fs::write(
        session.env.runtime.instance().settings(),
        json!({ "terminal": { "max_timeout_ms": 60_000 } }).to_string(),
    )
    .unwrap();
    let quick = session.terminal(json!({ "command": "echo rápido" })).await;

    assert_eq!(longer, timed_out("", 300));
    assert_eq!(omitted, timed_out("", 300));
    assert_eq!(zero, timed_out("", 300));
    assert_eq!(shorter, timed_out("", 200));
    assert_eq!(quick.content, "rápido\nProcess exited with code 0");
}

/// As linhas `first..=last` que o `seq` mostra.
fn numbers(first: u32, last: u32) -> String {
    (first..=last).fold(String::new(), |mut shown, number| {
        let _ = writeln!(shown, "{number}");
        shown
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_output_is_retained_in_pages_and_the_latest_comes_first() {
    let mut session = Session::new().await;

    let latest = session.terminal(json!({ "command": "seq 1 5000" })).await;
    let start = latest
        .content
        .find("`out_")
        .expect("o resultado não cita um handle")
        + 1;
    let handle = latest.content[start..start + 16].to_owned();
    let earlier = session
        .call("read_tool_output", json!({ "output": handle, "page": 1 }))
        .await;

    // As páginas são cortadas a partir do fim: a última leva as linhas inteiras que cabem em
    // 16 KiB, 3.271 linhas de 5 bytes, do 1730 ao 5000, e as 26 do desfecho.
    assert_eq!(
        latest,
        Answer {
            content: numbers(1730, 5000)
                + "Process exited with code 0\n\n"
                + &format!(
                    "[This output is too long for one result, so it was retained as `{handle}` \
                     in 2 pages; this is page 2, the latest. Read the earlier pages with \
                     read_tool_output.]"
                ),
            is_error: false,
        }
    );
    assert_eq!(
        earlier.content,
        numbers(1, 1729) + &format!("\n[Page 1 of 2 of `{handle}`.]")
    );
}

/// Espera `done` valer, ou desiste depois da paciência.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < PATIENCE, "{what} não aconteceu a tempo");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Se o processo com o pid gravado em `file` ainda existe.
fn alive(file: &Path) -> bool {
    let pid = fs::read_to_string(file).unwrap();
    std::process::Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_command_records_what_it_showed_and_its_session_is_killed() {
    let session = Session::new().await;
    let project = session.env.project();
    session.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(
                0,
                "toolu_1",
                "terminal",
                &json!({
                    "command": "sleep 30 & echo $! > fundo.pid; echo $$ > shell.pid; \
                                echo começou; touch pronto; wait",
                }),
            )
            + &message_end("tool_use", 5),
    ));
    let mut handle = session.env.start("Rode um comando").await;
    let thread = handle.thread();
    assert!(matches!(
        next(&mut handle).await,
        Some(TurnEvent::ToolStarted { name, .. }) if name == "terminal"
    ));
    eventually("o comando começar", || project.join("pronto").exists()).await;

    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    let transcript = session.env.runtime.transcript(thread).await.unwrap();
    let messages = &transcript.turns[0].messages;
    assert_eq!(
        messages.last().unwrap().content,
        [ContentBlock::ToolResult {
            tool_use_id: "toolu_1".to_owned(),
            content: "começou\nCommand was interrupted by the user".to_owned(),
            is_error: true,
        }]
    );
    eventually("o shell sair", || !alive(&project.join("shell.pid"))).await;
    eventually("o comando no fundo sair", || {
        !alive(&project.join("fundo.pid"))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_sees_the_visible_text_of_a_terminal_without_pagers() {
    let mut session = Session::new().await;

    let answer = session
        .terminal(json!({
            "command": "printf '\\033[1;31mvermelho\\033[0m\\n'; \
                        printf 'baixando 10%%\\rbaixando 100%%\\r\\n'; \
                        printf '\\033]0;título\\007fim\\n'; \
                        echo \"$TERM $PAGER $GIT_PAGER\"",
        }))
        .await;

    assert_eq!(
        answer.content,
        "vermelho\nbaixando 100%\nfim\ndumb cat cat\nProcess exited with code 0"
    );
}

/// Roda git em `dir`, fora do sandbox, para preparar um repositório.
#[cfg(target_os = "macos")]
fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Teste",
            "-c",
            "user.email=teste@exemplo.com",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// Um runtime com o sandbox ligado e a pasta temporária dos comandos em `scratch/tmp`, ao lado de
/// `scratch/fora`, uma pasta fora de tudo que o sandbox libera.
#[cfg(target_os = "macos")]
async fn sandboxed(scratch: &Path) -> Session {
    fs::create_dir_all(scratch.join("tmp")).unwrap();
    fs::create_dir_all(scratch.join("fora")).unwrap();
    let temp = scratch.join("tmp");
    Session::with(move |options| {
        options
            .with_temp_dir(temp)
            .with_setting(SANDBOX_SETTING, json!(true))
    })
    .await
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_sandbox_writes_only_in_the_checkout_the_temp_folder_and_the_caches() {
    let scratch = tempfile::tempdir().unwrap();
    let mut session = sandboxed(scratch.path()).await;
    let outside = fs::canonicalize(scratch.path().join("fora")).unwrap();
    fs::write(outside.join("lido.txt"), "lido\n").unwrap();
    let models = format!("{}/v1/models", session.server.base_url());

    let inside = session
        .terminal(json!({ "command": "echo dentro > dentro.txt && cat dentro.txt" }))
        .await;
    let elsewhere = session
        .terminal(json!({
            "command": format!("cat {0}/lido.txt; echo fora > {0}/escrito.txt", shown(&outside)),
        }))
        .await;
    let temp = session
        .terminal(json!({ "command": "echo temp > \"$TMPDIR/t.txt\" && cat \"$TMPDIR/t.txt\"" }))
        .await;
    let caches = session
        .terminal(json!({
            "command": "mkdir -p \"$HOME/.cache/pacote\" && echo cache > \"$HOME/.cache/pacote/c\" \
                        && cat \"$HOME/.cache/pacote/c\"; echo home > \"$HOME/h.txt\"",
        }))
        .await;
    let network = session
        .terminal(json!({
            "command": format!("curl -sS -o /dev/null -w '%{{http_code}}\\n' {models}"),
        }))
        .await;

    assert_eq!(inside.content, "dentro\nProcess exited with code 0");
    assert_eq!(
        fs::read_to_string(session.env.project().join("dentro.txt")).unwrap(),
        "dentro\n"
    );
    assert_eq!(
        elsewhere,
        Answer {
            content: format!(
                "lido\n/bin/sh: {}/escrito.txt: Operation not permitted\nProcess exited with code 1",
                shown(&outside)
            ),
            is_error: true,
        }
    );
    assert!(!outside.join("escrito.txt").exists());
    assert_eq!(temp.content, "temp\nProcess exited with code 0");
    assert_eq!(
        caches.content,
        "cache\n/bin/sh: $HOME/h.txt: Operation not permitted\nProcess exited with code 1"
            .replace("$HOME", &shown(&session.env.home()))
    );
    assert!(!session.env.home().join("h.txt").exists());
    assert_eq!(network.content, "200\nProcess exited with code 0");
    assert!(
        terminal_description(&session.server.requests()[0].json()).ends_with(
            "\n\n## Sandbox\n\nEvery command runs inside an OS sandbox. It can read any file and \
             use the network, but it can write only inside the checkout, the temporary directory \
             in `$TMPDIR` and the common package caches, and Git configuration, hooks and \
             attributes are read-only. A write anywhere else fails with `Operation not \
             permitted`: when that happens, tell the user what was blocked instead of working \
             around it."
        )
    );
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn in_the_sandbox_git_commits_but_its_config_hooks_and_attributes_are_read_only() {
    let scratch = tempfile::tempdir().unwrap();
    let mut session = sandboxed(scratch.path()).await;
    git(&session.env.project(), &["init", "-q"]);

    let commit = session
        .terminal(json!({
            "command": "echo a > a.txt && git add a.txt \
                        && git -c user.name=T -c user.email=t@t commit -qm primeiro \
                        && git log --format=%s",
        }))
        .await;
    let protected = session
        .terminal(json!({
            "command": "git config user.name Outro; echo x > .git/hooks/pre-commit; \
                        echo x > .git/info/attributes",
        }))
        .await;

    assert_eq!(commit.content, "primeiro\nProcess exited with code 0");
    assert_eq!(
        protected.content,
        "error: could not write config file .git/config: Operation not permitted\n\
         /bin/sh: .git/hooks/pre-commit: Operation not permitted\n\
         /bin/sh: .git/info/attributes: Operation not permitted\n\
         Process exited with code 1"
    );
}

/// Um runtime com o sandbox ligado, como o de [`sandboxed`], cujo checkout é uma worktree de
/// `scratch/principal`, um repositório com um commit. Devolve também o caminho do principal, sem
/// symlinks.
#[cfg(target_os = "macos")]
async fn sandboxed_worktree(scratch: &Path) -> (Session, std::path::PathBuf) {
    let main = scratch.join("principal");
    fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "início"]);
    let session = sandboxed(scratch).await;
    let checkout = session.env.project();
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "ramo",
            checkout.to_str().unwrap(),
        ],
    );
    (session, fs::canonicalize(main).unwrap())
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn in_a_checkout_that_is_a_worktree_the_sandbox_lets_git_commit_in_the_main_repository() {
    let scratch = tempfile::tempdir().unwrap();
    let (mut session, main) = sandboxed_worktree(scratch.path()).await;

    let commit = session
        .terminal(json!({
            "command": "echo b > b.txt && git add b.txt \
                        && git -c user.name=T -c user.email=t@t commit -qm segundo \
                        && git log --format=%s",
        }))
        .await;
    let protected = session
        .terminal(json!({
            "command": format!(
                "git config user.name Outro; echo x > {}/.git/hooks/pre-commit",
                shown(&main)
            ),
        }))
        .await;

    assert_eq!(
        commit.content,
        "segundo\ninício\nProcess exited with code 0"
    );
    assert_eq!(
        protected.content,
        format!(
            "error: could not write config file {0}/.git/config: Operation not permitted\n\
             /bin/sh: {0}/.git/hooks/pre-commit: Operation not permitted\n\
             Process exited with code 1",
            shown(&main)
        )
    );
}

#[cfg(not(target_os = "macos"))]
#[tokio::test(flavor = "multi_thread")]
async fn without_a_sandbox_on_the_platform_the_enabled_sandbox_refuses_to_run_the_command() {
    let mut session =
        Session::with(|options| options.with_setting(trama_runtime::SANDBOX_SETTING, true)).await;

    let refused = session
        .terminal(json!({ "command": "echo nunca > nunca.txt" }))
        .await;

    assert_eq!(
        refused,
        Answer {
            content: format!(
                "The terminal sandbox is enabled, but it could not be set up, so the command did \
                 not run: there is no terminal sandbox on {}; it exists only on macOS.",
                std::env::consts::OS
            ),
            is_error: true,
        }
    );
    assert!(!session.env.project().join("nunca.txt").exists());
}

/// Uma escrita fora do checkout num runtime com a pasta temporária dos comandos em `scratch/tmp`,
/// com o sandbox ligado no `settings.json` do workspace e as opções ajustadas por `adjust`.
#[cfg(target_os = "macos")]
async fn write_outside_with_the_workspace_sandbox(
    adjust: impl FnOnce(Options) -> Options,
) -> (Answer, bool) {
    let scratch = tempfile::tempdir().unwrap();
    let temp = scratch.path().join("tmp");
    fs::create_dir(&temp).unwrap();
    let mut session = Session::with(|options| adjust(options.with_temp_dir(temp))).await;
    let settings = session.env.project().join(".trama").join("settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(
        &settings,
        json!({ "sandbox": { "enabled": true } }).to_string(),
    )
    .unwrap();
    let target = scratch.path().join("fora.txt");

    let answer = session
        .terminal(
            json!({ "command": format!("{{ echo fora > {}; }} 2>/dev/null", shown(&target)) }),
        )
        .await;
    (answer, target.exists())
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_sandbox_setting_comes_from_the_settings_files_and_a_value_given_now_overrides_them() {
    let (from_file, written) = write_outside_with_the_workspace_sandbox(|options| options).await;
    let (overridden, written_anyway) = write_outside_with_the_workspace_sandbox(|options| {
        options.with_setting(SANDBOX_SETTING, false)
    })
    .await;

    assert_eq!(from_file.content, "Process exited with code 1");
    assert!(!written);
    assert_eq!(overridden.content, "Process exited with code 0");
    assert!(written_anyway);
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_command_cannot_forge_the_git_pointer_to_write_in_another_directory() {
    let scratch = tempfile::tempdir().unwrap();
    let mut session = sandboxed(scratch.path()).await;
    let outside = fs::canonicalize(scratch.path().join("fora")).unwrap();

    let forged = session
        .terminal(json!({
            "command": format!("printf 'gitdir: %s\\n' '{}' > .git", shown(&outside)),
        }))
        .await;
    let escaped = session
        .terminal(json!({
            "command": format!("echo escaped > '{}/escaped.txt'", shown(&outside)),
        }))
        .await;

    assert!(forged.is_error, "{forged:?}");
    assert!(escaped.is_error, "{escaped:?}");
    assert!(!outside.join("escaped.txt").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn in_a_worktree_a_command_cannot_point_the_common_git_directory_elsewhere() {
    let scratch = tempfile::tempdir().unwrap();
    let (mut session, _) = sandboxed_worktree(scratch.path()).await;
    let outside = fs::canonicalize(scratch.path().join("fora")).unwrap();

    let forged = session
        .terminal(json!({
            "command": format!(
                "echo '{}' > \"$(git rev-parse --git-dir)/commondir\"",
                shown(&outside)
            ),
        }))
        .await;
    let escaped = session
        .terminal(json!({
            "command": format!("echo escaped > '{}/escaped.txt'", shown(&outside)),
        }))
        .await;

    assert!(forged.is_error, "{forged:?}");
    assert!(escaped.is_error, "{escaped:?}");
    assert!(!outside.join("escaped.txt").exists());
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn a_git_directory_outside_the_checkout_is_writable_only_once_it_names_the_checkout() {
    let scratch = tempfile::tempdir().unwrap();
    let mut session = sandboxed(scratch.path()).await;
    let checkout = fs::canonicalize(session.env.project()).unwrap();
    let modules = scratch.path().join("modulos");
    fs::create_dir(&modules).unwrap();
    git(
        &checkout,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            modules.join("sub").to_str().unwrap(),
        ],
    );
    let commit = json!({
        "command": "echo a > a.txt && git add a.txt \
                    && git -c user.name=T -c user.email=t@t commit -qm primeiro \
                    && git log --format=%s",
    });

    let unconfirmed = session.terminal(commit.clone()).await;
    git(
        &checkout,
        &["config", "core.worktree", checkout.to_str().unwrap()],
    );
    let confirmed = session.terminal(commit).await;

    assert!(unconfirmed.is_error, "{unconfirmed:?}");
    assert!(
        unconfirmed.content.contains("Operation not permitted"),
        "{unconfirmed:?}"
    );
    assert_eq!(confirmed.content, "primeiro\nProcess exited with code 0");
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_git_protection_survives_renames_and_symlinks() {
    let scratch = tempfile::tempdir().unwrap();
    let mut session = sandboxed(scratch.path()).await;
    let checkout = session.env.project();
    git(&checkout, &["init", "-q"]);
    fs::write(checkout.join(".git/info/attributes"), "original\n").unwrap();
    fs::write(checkout.join("config-real"), "original\n").unwrap();
    std::os::unix::fs::symlink("../config-real", checkout.join(".git/config.worktree")).unwrap();
    let module = checkout.join(".git/modules/lib");
    fs::create_dir_all(&module).unwrap();
    fs::write(module.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(module.join("config"), "original\n").unwrap();

    let renamed = session
        .terminal(json!({
            "command": "mv .git/info .git/other && echo changed > .git/other/attributes",
        }))
        .await;
    let linked = session
        .terminal(json!({ "command": "echo changed > .git/config.worktree" }))
        .await;
    let module_moved = session
        .terminal(json!({ "command": "mv .git/modules/lib .git/modules/antigo" }))
        .await;
    let git_moved = session
        .terminal(json!({ "command": "mv .git .git-antigo" }))
        .await;

    assert!(renamed.is_error, "{renamed:?}");
    assert!(linked.is_error, "{linked:?}");
    assert!(module_moved.is_error, "{module_moved:?}");
    assert!(git_moved.is_error, "{git_moved:?}");
    for kept in [
        ".git/info/attributes",
        "config-real",
        ".git/modules/lib/config",
    ] {
        assert_eq!(
            fs::read_to_string(checkout.join(kept)).unwrap(),
            "original\n",
            "{kept}"
        );
    }
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn the_sandbox_writes_in_package_stores_but_not_in_package_manager_code() {
    let scratch = tempfile::tempdir().unwrap();
    let mut session = sandboxed(scratch.path()).await;
    let home = session.env.home();
    let toolchain = "go/pkg/mod/golang.org/toolchain@v0.0.1-go1.24.0.darwin-arm64/bin";
    for dir in [
        "Library/pnpm/store",
        ".yarn/berry/cache",
        ".pub-cache/hosted",
        ".pub-cache/bin",
        ".cache/node/corepack",
        toolchain,
    ] {
        fs::create_dir_all(home.join(dir)).unwrap();
    }
    let code = [
        "Library/pnpm/pnpm".to_owned(),
        ".yarn/berry/yarn.js".to_owned(),
        ".pub-cache/bin/flutterfire".to_owned(),
        ".cache/node/corepack/yarn.js".to_owned(),
        format!("{toolchain}/go"),
    ];

    let stores = session
        .terminal(json!({
            "command": "echo ok > \"$HOME/Library/pnpm/store/a\" \
                        && echo ok > \"$HOME/.yarn/berry/cache/a\" \
                        && echo ok > \"$HOME/.pub-cache/hosted/a\"",
        }))
        .await;
    let managers = session
        .terminal(json!({
            "command": format!(
                "for code in {}; do {{ echo changed > \"$HOME/$code\"; }} 2>/dev/null \
                 && echo \"gravou $code\"; done",
                code.join(" ")
            ),
        }))
        .await;

    assert_eq!(stores.content, "Process exited with code 0");
    assert_eq!(managers.content, "Process exited with code 1");
    for code in &code {
        assert!(!home.join(code).exists(), "{code}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_turn_records_how_long_each_command_ran() {
    let mut session = Session::new().await;

    session
        .call("terminal", json!({ "command": "sleep 0.2" }))
        .await;

    let thread = session.thread.unwrap();
    let transcript = session.env.runtime.transcript(thread).await.unwrap();
    let ran = transcript.turns[0].tool_durations["toolu_1"];
    assert!(ran >= 200, "the command ran for {ran}ms");
}
