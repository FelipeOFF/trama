//! Os hooks `command` das settings do Trama nas tools nativas de um turno de provider (I02, I04,
//! I09, I17, I18, I19, I53 do grill do M4b): o `PreToolUse` roda antes da tool e pode negá-la ou
//! reescrever o input, e o `PostToolUse` e o `PostToolUseFailure` rodam depois dela, na task da
//! chamada.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::xprotect;
use common::{Env, KEY, PATIENCE, Recorded, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{
    ContentBlock, HookEvent, HookNotice, HookNoticeKind, StopReason, ThreadId, TurnState,
};
use trama_runtime::{ModelSpec, Prompt, Settings, SettingsScope, TurnEvent, TurnHandle};

/// O resultado que o modelo recebe de uma chamada.
#[derive(Debug, PartialEq, Eq)]
struct Answer {
    content: String,
    is_error: bool,
}

/// O que um turno deixou: os eventos, a thread e o último request ao modelo.
struct Turned {
    events: Vec<TurnEvent>,
    thread: ThreadId,
    request: Value,
}

impl Turned {
    /// O resultado da chamada `id` no último request.
    fn answer(&self, id: &str) -> Answer {
        let found = self.request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
            .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
            .unwrap_or_else(|| panic!("o request não leva o resultado de {id}"));
        Answer {
            content: found["content"].as_str().unwrap().to_owned(),
            is_error: found["is_error"].as_bool().unwrap(),
        }
    }

    /// Os avisos de hook que saíram em eventos.
    fn notices(&self) -> Vec<&HookNotice> {
        self.events
            .iter()
            .filter_map(|event| match event {
                TurnEvent::Hook(notice) => Some(notice),
                _ => None,
            })
            .collect()
    }
}

/// Um turno em que o modelo chama tools, com hooks declarados nas settings.
struct Scene {
    server: TestServer,
    env: Env,
    /// Onde os scripts de hook guardam o que receberam.
    scratch: TempDir,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self {
            server,
            env,
            scratch: tempfile::tempdir().unwrap(),
        }
    }

    /// Um caminho na pasta dos scripts.
    fn scratch(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// O checkout, com o caminho sem symlinks.
    fn checkout(&self) -> PathBuf {
        fs::canonicalize(self.env.project()).unwrap()
    }

    /// Grava as settings da instância com este bloco `hooks`.
    fn instance_hooks(&self, hooks: &Value) {
        write(
            &self.env.runtime.instance().settings(),
            &json!({ "hooks": hooks }),
        );
    }

    /// Um script na pasta dos scripts, com o corpo em bash, para rodar com [`xprotect::bash`].
    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.scratch(name);
        fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
        path
    }

    /// Começa um turno em que o modelo pede, numa rodada, as chamadas `(id, tool, input)`, e
    /// depois para.
    async fn start(&self, calls: &[(&str, &str, Value)]) -> TurnHandle {
        let blocks: String = calls
            .iter()
            .enumerate()
            .map(|(index, (id, name, input))| tool_use_block(index, id, name, input))
            .collect();
        self.server.reply(Reply::sse(
            message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5),
        ));
        self.server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        self.env.start("Rode as tools").await
    }

    /// Roda um turno com as chamadas até o fim, que precisa ser `completed`.
    async fn turn(&self, calls: &[(&str, &str, Value)]) -> Turned {
        let handle = self.start(calls).await;
        let thread = handle.thread();
        let (events, outcome) = finish(handle).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        Turned {
            events,
            thread,
            request: self.server.requests().last().unwrap().json(),
        }
    }

    /// Roda um turno em que o modelo chama `terminal` com o comando, na chamada `toolu_1`.
    async fn terminal(&self, command: &str) -> Turned {
        self.turn(&[("toolu_1", "terminal", json!({ "command": command }))])
            .await
    }

    /// Os avisos de hook gravados no transcript da thread.
    async fn recorded(&self, thread: ThreadId) -> Vec<HookNotice> {
        let transcript = self.env.runtime.transcript(thread).await.unwrap();
        transcript
            .turns
            .iter()
            .flat_map(|record| &record.messages)
            .flat_map(|message| &message.content)
            .filter_map(|block| match block {
                ContentBlock::Hook(notice) => Some(notice.clone()),
                _ => None,
            })
            .collect()
    }
}

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

/// Um grupo de hooks do evento, com o matcher e os hooks.
fn group(matcher: &str, hooks: &[Value]) -> Value {
    json!([{ "matcher": matcher, "hooks": hooks }])
}

/// Um hook `command` na forma shell.
fn shell(command: &str) -> Value {
    json!({ "type": "command", "command": command })
}

/// Um hook `command` que roda o script.
fn script(path: &Path) -> Value {
    shell(&xprotect::bash(path))
}

/// O JSON que um hook gravou em `file` a partir do stdin.
fn received(file: &Path) -> Value {
    let text = fs::read_to_string(file)
        .unwrap_or_else(|error| panic!("o hook não gravou {}: {error}", file.display()));
    serde_json::from_str(&text).unwrap()
}

/// Um aviso de hook de uma tool, como o transcript o guarda.
fn notice(
    event: HookEvent,
    subject: &str,
    hook: &Path,
    kind: HookNoticeKind,
    text: &str,
) -> HookNotice {
    HookNotice {
        event,
        subject: Some(subject.to_owned()),
        hook: xprotect::bash(hook),
        kind,
        text: text.to_owned(),
    }
}

/// Espera o arquivo aparecer.
async fn appears(path: &Path) {
    let started = Instant::now();
    while !path.exists() {
        assert!(
            started.elapsed() < PATIENCE,
            "{} não apareceu",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Se o processo `pid` ainda existe.
fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pre_tool_use_hook_on_bash_gets_the_terminal_call_on_stdin_before_it_runs() {
    let scene = Scene::new().await;
    let stdin = scene.scratch("stdin.json");
    let ran = scene.scratch("ran");
    let order = scene.scratch("order");
    scene.instance_hooks(&json!({
        "PreToolUse": group("Bash", &[shell(&format!(
            "if test -e '{ran}'; then echo depois; else echo antes; fi > '{order}'; \
             cat > '{stdin}'",
            ran = ran.display(),
            order = order.display(),
            stdin = stdin.display()
        ))]),
    }));

    let command = format!("touch '{}'; echo oi", ran.display());
    let turned = scene.terminal(&command).await;

    assert_eq!(
        turned.answer("toolu_1"),
        Answer {
            content: "oi\nProcess exited with code 0".to_owned(),
            is_error: false,
        }
    );
    assert_eq!(fs::read_to_string(&order).unwrap(), "antes\n");
    let input = received(&stdin);
    assert_eq!(input["session_id"], turned.thread.to_string());
    assert_eq!(input["hook_event_name"], "PreToolUse");
    assert_eq!(input["tool_name"], "Bash");
    assert_eq!(input["tool_input"]["command"], command);
    assert_eq!(input["tool_use_id"], "toolu_1");
    assert_eq!(
        fs::canonicalize(input["cwd"].as_str().unwrap()).unwrap(),
        scene.checkout()
    );
    assert!(turned.notices().is_empty(), "{:?}", turned.notices());
    assert!(scene.recorded(turned.thread).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deny_keeps_the_tool_from_running_and_the_model_gets_the_reason() {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    let hook = scene.script(
        "deny.sh",
        r#"echo '{"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": "rm é proibido"}}'"#,
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[script(&hook)]) }));

    let turned = scene.terminal(&format!("touch '{}'", ran.display())).await;

    assert!(!ran.exists(), "a tool rodou");
    assert_eq!(
        turned.answer("toolu_1"),
        Answer {
            content: "A PreToolUse hook denied this tool call, so it did not run.\nReason: rm é \
                      proibido"
                .to_owned(),
            is_error: true,
        }
    );
    let blocked = notice(
        HookEvent::PreToolUse,
        "Bash",
        &hook,
        HookNoticeKind::Blocked,
        "rm é proibido",
    );
    assert_eq!(turned.notices(), [&blocked]);
    assert_eq!(scene.recorded(turned.thread).await, [blocked]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_http_hook_gets_the_call_by_post_and_its_json_denies_the_tool() {
    let scene = Scene::new().await;
    let endpoint = TestServer::start().await;
    endpoint.reply(Reply::json(
        200,
        json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": "rm é proibido",
        } }),
    ));
    let url = format!("{}/hooks/pre", endpoint.base_url());
    let ran = scene.scratch("ran");
    scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[json!({
        "type": "http",
        "url": url,
        "headers": { "X-Home": "$HOME", "X-Path": "$PATH" },
        "allowedEnvVars": ["HOME"],
    })]) }));

    let command = format!("touch '{}'", ran.display());
    let turned = scene.terminal(&command).await;

    assert!(!ran.exists(), "a tool rodou");
    assert_eq!(
        turned.answer("toolu_1"),
        Answer {
            content: "A PreToolUse hook denied this tool call, so it did not run.\nReason: rm é \
                      proibido"
                .to_owned(),
            is_error: true,
        }
    );
    let requests = endpoint.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(
        (request.method.as_str(), request.path.as_str()),
        ("POST", "/hooks/pre")
    );
    let input = request.json();
    assert_eq!(input["session_id"], turned.thread.to_string());
    assert_eq!(input["tool_name"], "Bash");
    assert_eq!(input["tool_input"], json!({ "command": command }));
    let home = scene.env.home().display().to_string();
    assert_eq!(request.header("x-home"), Some(home.as_str()));
    assert_eq!(request.header("x-path"), Some(""));
    let blocked = HookNotice {
        event: HookEvent::PreToolUse,
        subject: Some("Bash".to_owned()),
        hook: url,
        kind: HookNoticeKind::Blocked,
        text: "rm é proibido".to_owned(),
    };
    assert_eq!(scene.recorded(turned.thread).await, [blocked]);
}

#[tokio::test(flavor = "multi_thread")]
async fn exit_2_denies_with_the_stderr_as_the_reason() {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    let hook = scene.script("exit2.sh", "echo 'nada de touch' >&2; exit 2");
    scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[script(&hook)]) }));

    let turned = scene.terminal(&format!("touch '{}'", ran.display())).await;

    assert!(!ran.exists(), "a tool rodou");
    assert_eq!(
        turned.answer("toolu_1"),
        Answer {
            content: "A PreToolUse hook denied this tool call, so it did not run.\nReason: nada \
                      de touch"
                .to_owned(),
            is_error: true,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_and_defer_deny_with_the_note_that_trama_does_not_ask() {
    for decision in ["ask", "defer"] {
        let scene = Scene::new().await;
        let ran = scene.scratch("ran");
        let hook = scene.script(
            "ask.sh",
            &format!(
                r#"echo '{{"hookSpecificOutput": {{"permissionDecision": "{decision}", "permissionDecisionReason": "confira antes"}}}}'"#
            ),
        );
        scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[script(&hook)]) }));

        let turned = scene.terminal(&format!("touch '{}'", ran.display())).await;

        assert!(!ran.exists(), "a tool rodou com {decision}");
        assert_eq!(
            turned.answer("toolu_1"),
            Answer {
                content: "A PreToolUse hook asked to confirm this tool call with the user, but \
                          Trama does not ask for confirmation, so the call was denied and did \
                          not run.\nReason: confira antes"
                    .to_owned(),
                is_error: true,
            },
            "{decision}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_strongest_refusal_wins_and_every_hook_runs_to_the_end() {
    let scene = Scene::new().await;
    let finished = scene.scratch("finished");
    let ask = scene.script(
        "ask.sh",
        &format!(
            r#"sleep 0.3; touch '{}'; echo '{{"hookSpecificOutput": {{"permissionDecision": "ask", "permissionDecisionReason": "pergunte"}}}}'"#,
            finished.display()
        ),
    );
    let deny = scene.script(
        "deny.sh",
        r#"echo '{"hookSpecificOutput": {"permissionDecision": "deny", "permissionDecisionReason": "não"}}'"#,
    );
    let allow = scene.script(
        "allow.sh",
        r#"echo '{"hookSpecificOutput": {"permissionDecision": "allow"}}'"#,
    );
    scene.instance_hooks(&json!({
        "PreToolUse": group("*", &[script(&allow), script(&ask), script(&deny)]),
    }));

    let turned = scene.terminal("echo oi").await;

    assert!(finished.exists(), "o hook mais lento não terminou");
    assert_eq!(
        turned.answer("toolu_1").content,
        "A PreToolUse hook denied this tool call, so it did not run.\nReason: não"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn updated_input_rewrites_the_call_through_the_claude_code_fields() {
    let scene = Scene::new().await;
    let hook = scene.script(
        "rewrite.sh",
        r#"echo '{"hookSpecificOutput": {"hookEventName": "PreToolUse", "updatedInput": {"command": "echo reescrito"}}}'"#,
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[script(&hook)]) }));

    let turned = scene.terminal("echo original").await;

    assert_eq!(
        turned.answer("toolu_1"),
        Answer {
            content: "reescrito\nProcess exited with code 0".to_owned(),
            is_error: false,
        }
    );
    assert_eq!(
        turned.notices(),
        [&notice(
            HookEvent::PreToolUse,
            "Bash",
            &hook,
            HookNoticeKind::Rewrote,
            r#"{"command":"echo reescrito"}"#,
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn updated_input_of_read_comes_back_from_file_path_to_the_trama_path() {
    let scene = Scene::new().await;
    fs::write(scene.env.project().join("certo.txt"), "o certo\n").unwrap();
    fs::write(scene.env.project().join("errado.txt"), "o errado\n").unwrap();
    let hook = scene.script(
        "redirect.sh",
        r#"input=$(cat); path=$(echo "$input" | sed -E 's/.*"file_path":"([^"]*)errado.txt".*/\1certo.txt/'); echo "{\"hookSpecificOutput\": {\"updatedInput\": {\"file_path\": \"$path\"}}}""#,
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Read", &[script(&hook)]) }));

    let turned = scene
        .turn(&[("toolu_1", "read_file", json!({ "path": "errado.txt" }))])
        .await;

    let answer = turned.answer("toolu_1");
    assert!(!answer.is_error, "{answer:?}");
    assert!(answer.content.contains("o certo"), "{answer:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn additional_context_reaches_the_model_with_the_result() {
    let scene = Scene::new().await;
    let hook = scene.script(
        "context.sh",
        r#"echo '{"hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": "lembre de rodar os testes"}}'"#,
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[script(&hook)]) }));

    let turned = scene.terminal("echo oi").await;

    assert_eq!(
        turned.answer("toolu_1"),
        Answer {
            content: "oi\nProcess exited with code 0\n\n<system-reminder>\nPreToolUse hook \
                      additional context: lembre de rodar os testes\n</system-reminder>"
                .to_owned(),
            is_error: false,
        }
    );
    assert_eq!(
        turned.notices(),
        [&notice(
            HookEvent::PreToolUse,
            "Bash",
            &hook,
            HookNoticeKind::Context,
            "lembre de rodar os testes",
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_native_tools_appear_with_the_claude_code_names_and_fields() {
    let scene = Scene::new().await;
    fs::write(scene.env.project().join("nota.txt"), "uma nota\n").unwrap();
    let seen = scene.scratch("seen");
    fs::create_dir(&seen).unwrap();
    let hook = scene.script(
        "seen.sh",
        &format!(
            r#"input=$(cat); id=$(echo "$input" | sed -E 's/.*"tool_use_id":"([^"]*)".*/\1/'); echo "$input" > '{}'/$id.json"#,
            seen.display()
        ),
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("*", &[script(&hook)]) }));

    scene
        .turn(&[
            ("toolu_read", "read_file", json!({ "path": "nota.txt" })),
            (
                "toolu_edit",
                "edit_file",
                json!({ "path": "nota.txt", "edits": [{ "old_string": "uma", "new_string": "outra" }] }),
            ),
            ("toolu_grep", "grep", json!({ "pattern": "nota" })),
            ("toolu_fetch", "fetch", json!({ "url": "http://127.0.0.1:1/nada" })),
            ("toolu_list", "list_directory", json!({ "path": "." })),
        ])
        .await;

    let input = |id: &str| received(&seen.join(format!("{id}.json")));
    let file = scene.checkout().join("nota.txt");
    let real = |path: &Value| fs::canonicalize(path.as_str().unwrap()).unwrap();
    let read = input("toolu_read");
    assert_eq!(read["tool_name"], "Read");
    let fields: Vec<&String> = read["tool_input"].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["file_path"]);
    assert_eq!(real(&read["tool_input"]["file_path"]), file);
    let edit = input("toolu_edit");
    assert_eq!(edit["tool_name"], "Edit");
    assert_eq!(real(&edit["tool_input"]["file_path"]), file);
    assert_eq!(
        edit["tool_input"]["edits"],
        json!([{ "old_string": "uma", "new_string": "outra" }])
    );
    let grep = input("toolu_grep");
    assert_eq!(grep["tool_name"], "Grep");
    assert_eq!(grep["tool_input"]["pattern"], "nota");
    let fetch = input("toolu_fetch");
    assert_eq!(fetch["tool_name"], "WebFetch");
    assert_eq!(fetch["tool_input"]["url"], "http://127.0.0.1:1/nada");
    let list = input("toolu_list");
    assert_eq!(list["tool_name"], "list_directory");
    assert_eq!(list["tool_input"], json!({ "path": "." }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_edit_file_creates_appears_as_write_with_file_path_and_the_content() {
    let scene = Scene::new().await;
    let seen = scene.scratch("seen");
    fs::create_dir(&seen).unwrap();
    let hook = scene.script(
        "seen.sh",
        &format!(
            r#"input=$(cat); id=$(echo "$input" | sed -E 's/.*"tool_use_id":"([^"]*)".*/\1/'); echo "$input" > '{}'/$id.json"#,
            seen.display()
        ),
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Write", &[script(&hook)]) }));
    let creating = |path: &str, edits: Value| json!({ "path": path, "edits": edits });

    scene
        .turn(&[
            (
                "toolu_one",
                "edit_file",
                creating(
                    "um.txt",
                    json!([{ "old_string": "", "new_string": "primeiro\n" }]),
                ),
            ),
            (
                "toolu_more",
                "edit_file",
                creating(
                    "dois.txt",
                    json!([
                        { "old_string": "", "new_string": "a b\n" },
                        { "old_string": "b", "new_string": "c" },
                    ]),
                ),
            ),
        ])
        .await;

    let input = |id: &str| received(&seen.join(format!("{id}.json")));
    let real = |path: &Value| fs::canonicalize(path.as_str().unwrap()).unwrap();
    for (id, file, content) in [
        ("toolu_one", "um.txt", "primeiro\n"),
        ("toolu_more", "dois.txt", "a c\n"),
    ] {
        let write = input(id);
        assert_eq!(write["tool_name"], "Write");
        let mut fields: Vec<&String> = write["tool_input"].as_object().unwrap().keys().collect();
        fields.sort();
        assert_eq!(fields, ["content", "file_path"]);
        assert_eq!(
            real(&write["tool_input"]["file_path"]),
            scene.checkout().join(file)
        );
        assert_eq!(write["tool_input"]["content"], content);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn updated_input_of_write_comes_back_as_the_file_edit_file_creates() {
    let scene = Scene::new().await;
    let hook = scene.script(
        "rewrite.sh",
        r#"echo "{\"hookSpecificOutput\": {\"updatedInput\": {\"file_path\": \"$CLAUDE_PROJECT_DIR/outro.txt\", \"content\": \"reescrito\"}}}""#,
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Write", &[script(&hook)]) }));

    let turned = scene
        .turn(&[(
            "toolu_1",
            "edit_file",
            json!({ "path": "novo.txt", "edits": [{ "old_string": "", "new_string": "original" }] }),
        )])
        .await;

    let answer = turned.answer("toolu_1");
    assert!(!answer.is_error, "{answer:?}");
    let project = scene.env.project();
    assert_eq!(
        fs::read_to_string(project.join("outro.txt")).unwrap(),
        "reescrito"
    );
    assert!(!project.join("novo.txt").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_matcher_names_the_tools_it_runs_on() {
    let scene = Scene::new().await;
    let seen = scene.scratch("seen");
    scene.instance_hooks(&json!({
        "PreToolUse": group("Edit|Read", &[shell(&format!(
            "cat >> '{}'; echo >> '{}'",
            seen.display(),
            seen.display()
        ))]),
    }));
    fs::write(scene.env.project().join("nota.txt"), "uma nota\n").unwrap();

    scene
        .turn(&[
            ("toolu_bash", "terminal", json!({ "command": "true" })),
            ("toolu_read", "read_file", json!({ "path": "nota.txt" })),
        ])
        .await;

    let lines = fs::read_to_string(&seen).unwrap();
    let names: Vec<String> = lines
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap()["tool_name"].to_string())
        .collect();
    assert_eq!(names, ["\"Read\""]);
}

#[tokio::test(flavor = "multi_thread")]
async fn post_tool_use_gets_the_result_and_adds_context_or_replaces_it() {
    let scene = Scene::new().await;
    let stdin = scene.scratch("post.json");
    let context = scene.script(
        "context.sh",
        &format!(
            r#"cat > '{}'; echo '{{"hookSpecificOutput": {{"hookEventName": "PostToolUse", "additionalContext": "saída conferida"}}}}'"#,
            stdin.display()
        ),
    );
    let replace = scene.script(
        "replace.sh",
        r#"echo '{"hookSpecificOutput": {"hookEventName": "PostToolUse", "updatedToolOutput": "saída filtrada"}}'"#,
    );
    scene.instance_hooks(&json!({
        "PostToolUse": group("Bash", &[script(&context), script(&replace)]),
    }));

    let turned = scene.terminal("echo comprida").await;

    assert_eq!(
        turned.answer("toolu_1"),
        Answer {
            content: "saída filtrada\n\n<system-reminder>\nPostToolUse hook additional \
                      context: saída conferida\n</system-reminder>"
                .to_owned(),
            is_error: false,
        }
    );
    let input = received(&stdin);
    assert_eq!(input["hook_event_name"], "PostToolUse");
    assert_eq!(input["tool_name"], "Bash");
    assert_eq!(input["tool_input"]["command"], "echo comprida");
    assert_eq!(
        input["tool_response"],
        "comprida\nProcess exited with code 0"
    );
    assert!(input["duration_ms"].is_u64(), "{input}");
    let kinds: Vec<HookNoticeKind> = turned.notices().iter().map(|notice| notice.kind).collect();
    assert_eq!(kinds, [HookNoticeKind::Context, HookNoticeKind::Rewrote]);
}

#[tokio::test(flavor = "multi_thread")]
async fn post_tool_use_failure_runs_when_the_tool_fails_instead_of_post_tool_use() {
    let scene = Scene::new().await;
    let failure = scene.scratch("failure.json");
    let success = scene.scratch("success.json");
    scene.instance_hooks(&json!({
        "PostToolUse": group("Bash", &[shell(&format!("cat > '{}'", success.display()))]),
        "PostToolUseFailure": group("Bash", &[shell(&format!(
            "cat > '{}'; echo '{{\"hookSpecificOutput\": {{\"additionalContext\": \"veja o log\"}}}}'",
            failure.display()
        ))]),
    }));

    let turned = scene.terminal("echo quebrou >&2; exit 3").await;

    assert!(!success.exists(), "o PostToolUse rodou numa falha");
    let input = received(&failure);
    assert_eq!(input["hook_event_name"], "PostToolUseFailure");
    assert_eq!(input["error"], "quebrou\nProcess exited with code 3");
    assert_eq!(input["is_interrupt"], false);
    assert_eq!(
        turned.answer("toolu_1"),
        Answer {
            content: "quebrou\nProcess exited with code 3\n\n<system-reminder>\n\
                      PostToolUseFailure hook additional context: veja o log\n\
                      </system-reminder>"
                .to_owned(),
            is_error: true,
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn post_tool_use_failure_runs_when_the_turn_interrupts_the_tool() {
    let scene = Scene::new().await;
    let started = scene.scratch("started");
    let failure = scene.scratch("failure.json");
    scene.instance_hooks(&json!({
        "PostToolUseFailure": group("Bash", &[shell(&format!("cat > '{}'", failure.display()))]),
    }));
    let mut handle = scene
        .start(&[(
            "toolu_1",
            "terminal",
            json!({ "command": format!("touch '{}'; sleep 30", started.display()) }),
        )])
        .await;

    appears(&started).await;
    handle.cancel();
    while handle.next_event().await.is_some() {}
    let outcome = handle.outcome().await.unwrap();

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    let input = received(&failure);
    assert_eq!(input["is_interrupt"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_exec_form_runs_the_program_with_its_arguments_and_no_shell() {
    let scene = Scene::new().await;
    let out = scene.scratch("exec.txt");
    // O hook executa o programa: o script se acha pelo `$0` e grava ao lado de si.
    let program = scene.scratch("exec.sh");
    xprotect::known_executable(
        &program,
        r#"#!/bin/bash
{ printf '%s\n' "$@"; pwd -P; echo "$CLAUDE_PROJECT_DIR"; echo "$TRAMA_PROJECT_DIR"; test -t 0 || echo sem-tty; } > "$(dirname "$0")/exec.txt"
"#,
    );
    scene.instance_hooks(&json!({
        "PreToolUse": group("Bash", &[json!({
            "type": "command",
            "command": program.display().to_string(),
            "args": ["um arg só", "$HOME", "${CLAUDE_PROJECT_DIR}/x"],
        })]),
    }));

    scene.terminal("true").await;

    let checkout = scene.checkout();
    let real = |path: &str| fs::canonicalize(path).unwrap();
    let written = fs::read_to_string(&out).unwrap();
    let lines: Vec<&str> = written.lines().collect();
    assert_eq!(lines.len(), 7, "{written}");
    assert_eq!(lines[..2], ["um arg só", "$HOME"]);
    assert_eq!(real(lines[2].strip_suffix("/x").unwrap()), checkout);
    assert_eq!(lines[3], checkout.display().to_string());
    assert_eq!(real(lines[4]), checkout);
    assert_eq!(real(lines[5]), checkout);
    assert_eq!(lines[6], "sem-tty");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_matching_hooks_run_at_the_same_time() {
    let scene = Scene::new().await;
    let (a, b) = (scene.scratch("a"), scene.scratch("b"));
    let waits = |mine: &Path, other: &Path| {
        json!({
            "type": "command",
            "command": format!(
                "touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done",
                mine.display(),
                other.display()
            ),
            // Em série, os dois se esperariam até o prazo e deixariam um aviso.
            "timeout": 60,
        })
    };
    scene.instance_hooks(&json!({
        "PreToolUse": group("Bash", &[waits(&a, &b), waits(&b, &a)]),
    }));

    let turned = scene.terminal("echo oi").await;

    assert!(turned.notices().is_empty(), "{:?}", turned.notices());
    assert_eq!(
        turned.answer("toolu_1").content,
        "oi\nProcess exited with code 0"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_or_slow_hook_lets_the_tool_run_and_leaves_a_notice() {
    let scene = Scene::new().await;
    let failing = scene.script("failing.sh", "echo 'deu ruim' >&2; exit 1");
    let slow = scene.script("slow.sh", "sleep 30");
    let invalid = scene.script("invalid.sh", "echo '{ quebrado }'");
    let killed = scene.script("killed.sh", "kill -9 $$");
    let missing = scene.scratch("nao-existe");
    scene.instance_hooks(&json!({
        "PreToolUse": group("Bash", &[
            script(&failing),
            json!({ "type": "command", "command": xprotect::bash(&slow), "timeout": 0.5 }),
            script(&invalid),
            script(&killed),
            json!({ "type": "command", "command": missing.display().to_string(), "args": [] }),
        ]),
    }));

    let turned = scene.terminal("echo oi").await;

    assert_eq!(
        turned.answer("toolu_1").content,
        "oi\nProcess exited with code 0"
    );
    let failed: Vec<(String, String)> = scene
        .recorded(turned.thread)
        .await
        .into_iter()
        .map(|notice| {
            assert_eq!(notice.kind, HookNoticeKind::Failed);
            (notice.hook, notice.text)
        })
        .collect();
    assert_eq!(failed.len(), 5, "{failed:?}");
    assert_eq!(
        failed[0],
        (
            xprotect::bash(&failing),
            "saiu com o código 1: deu ruim".to_owned()
        )
    );
    assert_eq!(failed[1].1, "passou de 0.5 s e foi morto");
    assert!(
        failed[2].1.starts_with("a saída não é um JSON válido"),
        "{failed:?}"
    );
    assert_eq!(failed[3].1, "foi morto por um sinal");
    assert!(failed[4].1.starts_with("não começou: "), "{failed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_turn_kills_the_process_group_of_the_running_hooks() {
    let scene = Scene::new().await;
    let pid = scene.scratch("pid");
    let ran = scene.scratch("ran");
    let hook = scene.script(
        "hang.sh",
        &format!(
            "sleep 60 & echo $! > '{pid}.tmp'; mv '{pid}.tmp' '{pid}'; wait",
            pid = pid.display()
        ),
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[script(&hook)]) }));
    let mut handle = scene
        .start(&[(
            "toolu_1",
            "terminal",
            json!({ "command": format!("touch '{}'", ran.display()) }),
        )])
        .await;

    appears(&pid).await;
    let child = fs::read_to_string(&pid).unwrap().trim().to_owned();
    assert!(alive(&child));
    handle.cancel();
    while handle.next_event().await.is_some() {}
    let outcome = handle.outcome().await.unwrap();

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert!(!ran.exists(), "a tool rodou depois do cancelamento");
    let started = Instant::now();
    while alive(&child) {
        assert!(
            started.elapsed() < PATIENCE,
            "o processo do hook sobreviveu"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_system_message_is_a_notice_and_the_secrets_are_redacted() {
    let scene = Scene::new().await;
    let hook = scene.script(
        "warn.sh",
        &format!(r#"echo '{{"systemMessage": "a chave é {KEY}"}}'"#),
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[script(&hook)]) }));

    let turned = scene.terminal("echo oi").await;

    let warned = notice(
        HookEvent::PreToolUse,
        "Bash",
        &hook,
        HookNoticeKind::Message,
        "a chave é [redacted]",
    );
    assert_eq!(turned.notices(), [&warned]);
    assert_eq!(scene.recorded(turned.thread).await, [warned]);
    for request in scene.server.requests() {
        let body = String::from_utf8_lossy(&request.body);
        assert!(!body.contains("a chave é"), "{body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hooks_of_the_instance_and_of_the_workspace_add_up() {
    let scene = Scene::new().await;
    let (instance, workspace) = (scene.scratch("instancia"), scene.scratch("workspace"));
    scene.instance_hooks(&json!({
        "PreToolUse": group("Bash", &[shell(&format!("touch '{}'", instance.display()))]),
    }));
    write(
        &scene.env.project().join(".trama/settings.json"),
        &json!({ "hooks": {
            "PreToolUse": group("Bash", &[shell(&format!("touch '{}'", workspace.display()))]),
        } }),
    );

    scene.terminal("true").await;

    assert!(instance.exists(), "o hook da instância não rodou");
    assert!(workspace.exists(), "o hook do workspace não rodou");
}

#[tokio::test(flavor = "multi_thread")]
async fn disable_all_hooks_turns_every_hook_off_and_the_workspace_can_turn_them_back_on() {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    write(
        &scene.env.runtime.instance().settings(),
        &json!({
            "disableAllHooks": true,
            "hooks": { "PreToolUse": group("Bash", &[shell(&format!("touch '{}'", ran.display()))]) },
        }),
    );

    scene.terminal("true").await;
    assert!(!ran.exists(), "o hook rodou com disableAllHooks");

    write(
        &scene.env.project().join(".trama/settings.json"),
        &json!({ "disableAllHooks": false }),
    );
    scene.terminal("true").await;
    assert!(ran.exists(), "o false do workspace não religou os hooks");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_group_with_a_broken_matcher_is_left_out_with_a_warning() {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    write(
        &scene.env.runtime.instance().settings(),
        &json!({ "hooks": { "PreToolUse": [
            { "matcher": "Bash(", "hooks": [shell("true")] },
            { "matcher": "Bash", "hooks": [shell(&format!("touch '{}'", ran.display()))] },
        ] } }),
    );

    let turned = scene.terminal("true").await;

    assert!(ran.exists(), "o grupo que vale não rodou");
    let warned: Vec<&Vec<String>> = turned
        .events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::HooksLeftOut { problems } => Some(problems),
            _ => None,
        })
        .collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
    assert!(
        warned[0][0].starts_with(&format!(
            "o hook `hooks.PreToolUse[0]` em {} não vale e fica de fora: o matcher \"Bash(\" não é \
             uma regex válida",
            scene.env.runtime.instance().settings().display()
        )),
        "{warned:?}"
    );
}

/// Um bloco `hooks` com um evento, uma chave de grupo e uma chave de hook que o Trama não conhece,
/// como os de um Claude Code mais novo, e um hook que vale, que cria `ran`.
fn unknown_blocks(ran: &Path) -> Value {
    json!({
        "PreToolUze": group("Bash", &[shell("true")]),
        "PreToolUse": [
            { "matcher": "Bash", "hooks": [shell("true")], "priority": 1 },
            { "matcher": "Bash", "hooks": [
                { "type": "command", "comand": "true" },
                shell(&format!("touch '{}'", ran.display())),
            ] },
        ],
    })
}

/// Os avisos dos blocos de [`unknown_blocks`] no arquivo.
fn unknown_warnings(file: &Path) -> Vec<String> {
    let file = file.display();
    vec![
        format!(
            "o hook `hooks.PreToolUse[0]` em {file} não vale e fica de fora: a chave `priority` \
             não existe"
        ),
        format!(
            "o hook `hooks.PreToolUse[1].hooks[0]` em {file} não vale e fica de fora: a chave \
             `comand` não existe"
        ),
        format!(
            "o hook `hooks.PreToolUze` em {file} não vale e fica de fora: o evento não existe no \
             Claude Code"
        ),
    ]
}

#[test]
fn a_hooks_block_with_an_unknown_event_or_field_does_not_refuse_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    write(
        &file,
        &json!({ "auto_resume": false, "hooks": unknown_blocks(&dir.path().join("ran")) }),
    );

    let problems = Settings::check_file(&file, SettingsScope::Workspace).unwrap();

    assert!(problems.is_empty(), "{problems:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_hooks_block_is_left_out_of_the_turn_with_a_warning_and_the_rest_holds() {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    let file = scene.env.runtime.instance().settings();
    write(&file, &json!({ "hooks": unknown_blocks(&ran) }));

    let turned = scene.terminal("true").await;

    assert!(ran.exists(), "o hook que vale não rodou");
    let mut warned: Vec<String> = turned
        .events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::HooksLeftOut { problems } => Some(problems),
            _ => None,
        })
        .flatten()
        .cloned()
        .collect();
    warned.sort();
    assert_eq!(warned, unknown_warnings(&file));
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_check_warns_about_an_unknown_hooks_block_and_passes() {
    let scene = Scene::new().await;
    let file = scene.env.runtime.instance().settings();
    write(
        &file,
        &json!({ "hooks": unknown_blocks(&scene.scratch("ran")) }),
    );

    let check = scene.env.runtime.check_settings(None).await.unwrap();

    assert!(check.problems.is_empty(), "{:?}", check.problems);
    let mut warnings = check.warnings;
    warnings.sort();
    assert_eq!(warnings, unknown_warnings(&file));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_of_the_claude_agent_does_not_run_the_trama_hooks() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Feito")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let scratch = tempfile::tempdir().unwrap();
    let ran = scratch.path().join("ran");
    let every = |event: &str| {
        (
            event.to_owned(),
            group("*", &[shell(&format!("touch '{}'", ran.display()))]),
        )
    };
    let hooks: serde_json::Map<String, Value> = ["PreToolUse", "PostToolUse", "PostToolUseFailure"]
        .into_iter()
        .map(every)
        .collect();
    write(
        &env.runtime.instance().settings(),
        &json!({ "hooks": hooks }),
    );
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let (events, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(!ran.exists(), "um hook do Trama rodou no turno do agente");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::Hook(_))),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_handler_that_does_not_run_yet_warns_once_per_turn_and_a_command_without_command_is_left_out()
 {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    scene.instance_hooks(&json!({
        "PreToolUse": group("Bash", &[
            json!({ "type": "agent", "prompt": "Confira" }),
            json!({ "type": "command" }),
            shell(&format!("touch '{}'", ran.display())),
        ]),
    }));

    let turned = scene
        .turn(&[
            ("toolu_1", "terminal", json!({ "command": "echo oi" })),
            ("toolu_2", "terminal", json!({ "command": "echo de novo" })),
        ])
        .await;

    assert_eq!(
        turned.answer("toolu_1").content,
        "oi\nProcess exited with code 0"
    );
    assert!(ran.exists(), "o hook command não rodou");
    let skipped: Vec<(&str, &str)> = turned
        .notices()
        .into_iter()
        .map(|notice| {
            assert_eq!(notice.kind, HookNoticeKind::Skipped);
            (notice.hook.as_str(), notice.text.as_str())
        })
        .collect();
    assert_eq!(
        skipped,
        [(
            "agent",
            "o Trama aceita hooks do tipo `agent` e ainda não os roda"
        )],
        "o tipo avisa uma vez no turno, mesmo com duas chamadas"
    );
    assert_eq!(scene.recorded(turned.thread).await.len(), 1);
    let warned: Vec<&String> = turned
        .events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::HooksLeftOut { problems } => Some(problems),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        warned,
        [&format!(
            "o hook `hooks.PreToolUse[0].hooks[1]` em {} não vale e fica de fora: o hook \
             `command` precisa de `command`",
            scene.env.runtime.instance().settings().display()
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_status_message_shows_while_the_hook_runs_and_stays_out_of_the_transcript() {
    let scene = Scene::new().await;
    let hook = scene.script("confere.sh", "sleep 0.2");
    scene.instance_hooks(&json!({
        "PreToolUse": group("Bash", &[json!({
            "type": "command",
            "command": xprotect::bash(&hook),
            "statusMessage": "Conferindo o comando",
        })]),
    }));

    let turned = scene.terminal("echo oi").await;

    assert_eq!(
        turned.notices(),
        [&notice(
            HookEvent::PreToolUse,
            "Bash",
            &hook,
            HookNoticeKind::Running,
            "Conferindo o comando",
        )]
    );
    let started = turned
        .events
        .iter()
        .position(|event| matches!(event, TurnEvent::ToolStarted { .. }))
        .unwrap();
    let running = turned
        .events
        .iter()
        .position(|event| matches!(event, TurnEvent::Hook(_)))
        .unwrap();
    assert!(started < running, "{:?}", turned.events);
    assert!(scene.recorded(turned.thread).await.is_empty());
}

/// Os corpos dos requests à Messages API, na ordem em que chegaram.
fn conversation_requests(server: &TestServer) -> Vec<Value> {
    server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path.ends_with("/messages"))
        .map(Recorded::json)
        .collect()
}

/// Os blocos de todas as mensagens do request.
fn blocks(request: &Value) -> Vec<Value> {
    request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .collect()
}

/// Se o request leva o resultado da tool call `id`.
fn answered(request: &Value, id: &str) -> bool {
    blocks(request)
        .iter()
        .any(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
}

/// Se o request leva um bloco com este texto.
fn has_text(request: &Value, text: &str) -> bool {
    blocks(request)
        .iter()
        .any(|block| block["text"].as_str() == Some(text))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_context_of_an_async_hook_reaches_the_model_in_the_next_request() {
    let scene = Scene::new().await;
    let pid = scene.scratch("pid");
    let second = scene.scratch("segunda");
    // O hook em segundo plano só responde depois de a segunda chamada começar, quando o request
    // dela já saiu: sob carga, ele não chega antes desse request.
    let background = scene.script(
        "testes.sh",
        &format!(
            r#"echo $$ > '{pid}'; while [ ! -e '{second}' ]; do sleep 0.05; done; echo '{{"hookSpecificOutput": {{"hookEventName": "PostToolUse", "additionalContext": "os testes passaram"}}}}'"#,
            pid = pid.display(),
            second = second.display()
        ),
    );
    // A segunda chamada só roda depois que o hook em segundo plano saiu e o motor leu a resposta.
    let waits = scene.script(
        "espera.sh",
        &format!(
            "touch '{second}'; \
             while [ ! -s '{pid}' ] || kill -0 \"$(cat '{pid}')\" 2>/dev/null; do sleep 0.05; done; \
             sleep 0.5",
            pid = pid.display(),
            second = second.display()
        ),
    );
    scene.instance_hooks(&json!({
        "PostToolUse": group("Bash", &[json!({
            "type": "command",
            "command": xprotect::bash(&background),
            "async": true,
            "if": "Bash(echo primeira*)",
        })]),
        "PreToolUse": group("Bash", &[json!({
            "type": "command",
            "command": xprotect::bash(&waits),
            "if": "Bash(echo segunda*)",
        })]),
    }));
    for (id, command) in [("toolu_1", "echo primeira"), ("toolu_2", "echo segunda")] {
        let index = usize::from(id == "toolu_2");
        scene.server.reply(Reply::sse(
            message_start(&format!("msg_{index}"), 10)
                + &tool_use_block(0, id, "terminal", &json!({ "command": command }))
                + &message_end("tool_use", 5),
        ));
    }
    scene.server.reply(Reply::sse(
        message_start("msg_3", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));

    let handle = scene.env.start("Rode as tools").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert!(
        matches!(outcome.turn.state, TurnState::Completed { .. }),
        "{:?}",
        outcome.turn.state
    );
    // Os requests da conversa, pelo que levam: um retry ou outro request ao servidor não mudam
    // qual é qual.
    let conversation = conversation_requests(&scene.server);
    let reminder = "<system-reminder>\nPostToolUse hook additional context: os testes \
                    passaram\n</system-reminder>";
    let before: Vec<&Value> = conversation
        .iter()
        .filter(|request| answered(request, "toolu_1") && !answered(request, "toolu_2"))
        .collect();
    assert!(!before.is_empty(), "{conversation:?}");
    assert!(
        !before.iter().any(|request| has_text(request, reminder)),
        "o contexto chegou cedo demais: {before:?}"
    );
    let after = conversation
        .iter()
        .find(|request| answered(request, "toolu_2"))
        .unwrap();
    assert!(has_text(after, reminder), "{after}");
    let context = HookNotice {
        event: HookEvent::PostToolUse,
        subject: Some("Bash".to_owned()),
        hook: xprotect::bash(&background),
        kind: HookNoticeKind::Context,
        text: "os testes passaram".to_owned(),
    };
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::Hook(notice) if *notice == context)),
        "{events:?}"
    );
    assert_eq!(scene.recorded(thread).await, [context]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_async_rewake_that_exits_2_after_the_last_request_wakes_the_model_in_the_same_turn() {
    let scene = Scene::new().await;
    let (gate, pid) = (scene.scratch("gate"), scene.scratch("pid"));
    let rewake = scene.script(
        "testes.sh",
        &format!(
            "echo $$ > '{pid}'; while [ ! -e '{gate}' ]; do sleep 0.05; done; \
             echo 'os testes falharam' >&2; exit 2",
            pid = pid.display(),
            gate = gate.display()
        ),
    );
    // O `Stop` só sai depois que o hook em segundo plano saiu: o bloqueio dele chega depois do
    // último request e antes de o turno fechar.
    let stop = scene.script(
        "espera.sh",
        &format!(
            "touch '{gate}'; \
             while [ ! -s '{pid}' ] || kill -0 \"$(cat '{pid}')\" 2>/dev/null; do sleep 0.05; done",
            pid = pid.display(),
            gate = gate.display()
        ),
    );
    scene.instance_hooks(&json!({
        "PostToolUse": group("Bash", &[json!({
            "type": "command",
            "command": xprotect::bash(&rewake),
            "asyncRewake": true,
        })]),
        "Stop": [{ "hooks": [script(&stop)] }],
    }));
    scene.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "terminal", &json!({ "command": "echo oi" }))
            + &message_end("tool_use", 5),
    ));
    for (id, text) in [("msg_2", "Pronto."), ("msg_3", "Corrigido.")] {
        scene.server.reply(Reply::sse(
            message_start(id, 10) + &text_block(0, &[text]) + &message_end("end_turn", 1),
        ));
    }

    let (events, outcome) = finish(scene.env.start("Rode os testes").await).await;

    assert!(
        matches!(outcome.turn.state, TurnState::Completed { .. }),
        "{:?}",
        outcome.turn.state
    );
    let requests = scene.server.requests();
    assert_eq!(requests.len(), 3, "o turno fechou sem acordar o modelo");
    let reminder = "<system-reminder>\nPostToolUse hook additional context: os testes \
                    falharam\n</system-reminder>";
    let texts: Vec<String> = requests[2].json()["messages"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .collect();
    assert!(texts.iter().any(|text| text == reminder), "{texts:?}");
    assert!(texts.iter().any(|text| text == "Pronto."), "{texts:?}");
    let context = HookNotice {
        event: HookEvent::PostToolUse,
        subject: Some("Bash".to_owned()),
        hook: xprotect::bash(&rewake),
        kind: HookNoticeKind::Context,
        text: "os testes falharam".to_owned(),
    };
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::Hook(notice) if *notice == context)),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_false_stops_the_turn_after_the_tools_without_denying_them() {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    let hook = scene.script(
        "para.sh",
        r#"echo '{"continue": false, "stopReason": "chega por hoje"}'"#,
    );
    scene.instance_hooks(&json!({ "PreToolUse": group("Bash", &[script(&hook)]) }));

    let handle = scene
        .start(&[(
            "toolu_1",
            "terminal",
            json!({ "command": format!("touch '{}'", ran.display()) }),
        )])
        .await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert!(ran.exists(), "o continue: false negou a tool");
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::ToolUse
        }
    );
    assert_eq!(
        scene.server.requests().len(),
        1,
        "o turno mandou outro request"
    );
    assert_eq!(
        scene.recorded(thread).await,
        [notice(
            HookEvent::PreToolUse,
            "Bash",
            &hook,
            HookNoticeKind::Stopped,
            "chega por hoje",
        )]
    );
}
