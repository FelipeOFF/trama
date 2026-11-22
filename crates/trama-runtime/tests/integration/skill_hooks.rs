//! Os hooks do frontmatter de uma skill invocada, pela API do runtime (I13 do grill do M4b): eles
//! passam a valer quando a skill é invocada, pela tool `skill` ou pelo `/nome`, e continuam até o
//! fim da thread, inclusive num turno de outro processo. O `once` tira o hook depois da primeira
//! execução bem-sucedida, e isso também fica gravado. Um hook da skill igual a um das settings
//! roda uma vez (I47).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{ThreadId, TurnState};
use trama_runtime::{Prompt, Runtime, TurnHandle};

/// O limite para um turno de várias rodadas terminar, folgado para a máquina carregada: o teste
/// espera o fim do turno, e o limite só declara a falha.
const PATIENCE: Duration = Duration::from_secs(60);

/// Um projeto aberto como workspace, com um modelo roteirizado e uma pasta para os scripts.
struct Project {
    server: TestServer,
    env: Env,
    scratch: TempDir,
}

impl Project {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        env.runtime.open_workspace(env.project()).await.unwrap();
        Self {
            server,
            env,
            scratch: tempfile::tempdir().unwrap(),
        }
    }

    /// A skill pessoal `name` com este bloco `hooks` no frontmatter.
    fn skill(&self, name: &str, hooks: &Value) {
        let dir = self.env.home().join(".agents/skills").join(name);
        fs::create_dir_all(&dir).unwrap();
        let hooks = serde_json::to_string(hooks).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\ndescription: Guarda\nhooks: {hooks}\n---\nGuarde."),
        )
        .unwrap();
    }

    /// Um hook `command` que acrescenta ao arquivo `log` o nome do arquivo que o `Read` lê e sai
    /// com `exit`, com o campo `once` quando ele vem.
    fn logging(&self, log: &str, exit: u8, once: Option<bool>) -> Value {
        let path = self.scratch.path().join(format!("{log}.sh"));
        fs::write(
            &path,
            format!(
                "#!/bin/bash\nprintf '%s\\n' \"$(sed -n 's/.*\"file_path\":\"[^\"]*\\/\\([^\"/]*\\)\".*/\\1/p')\" \
                 >> '{}'\nexit {exit}\n",
                self.log(log).display()
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        let mut hook = json!({ "type": "command", "command": format!("'{}'", path.display()) });
        if let Some(once) = once {
            hook["once"] = once.into();
        }
        hook
    }

    fn log(&self, name: &str) -> PathBuf {
        self.scratch.path().join(format!("{name}.log"))
    }

    /// Os arquivos que o hook de `name` viu ler, um por linha.
    fn seen(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.log(name))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// O modelo chama a tool `name` com `input` numa rodada.
    fn call(&self, name: &str, input: &Value) {
        self.server.reply(Reply::sse(
            message_start("msg_c", 10)
                + &tool_use_block(0, "toolu_1", name, input)
                + &message_end("tool_use", 5),
        ));
    }

    fn answer(&self) {
        self.server.reply(Reply::sse(
            message_start("msg_t", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
    }

    /// O modelo lê o arquivo `<word>` em cada rodada e depois para.
    fn read(&self, words: &[&str]) {
        for word in words {
            self.call("read_file", &json!({ "path": word }));
        }
        self.answer();
    }

    /// Roda um turno numa thread nova com o prompt e devolve a thread.
    async fn start(&self, prompt: &str) -> ThreadId {
        let handle = self.env.start(prompt).await;
        let thread = handle.thread();
        completed(handle).await;
        thread
    }

    /// Outro runtime na mesma instância, como o de outro processo.
    async fn other_process(&self) -> Runtime {
        self.env
            .other_runtime(&self.server, |options| options)
            .await
    }
}

/// Lê os eventos do turno até o fim, que precisa ser `completed`.
async fn completed(mut handle: TurnHandle) {
    let outcome = tokio::time::timeout(PATIENCE, async move {
        while handle.next_event().await.is_some() {}
        handle.outcome().await.unwrap()
    })
    .await
    .expect("o turno não terminou a tempo");
    assert!(
        matches!(outcome.turn.state, TurnState::Completed { .. }),
        "{outcome:?}"
    );
}

/// Manda o prompt à thread pelo runtime e espera o turno terminar.
async fn prompt(runtime: &Runtime, thread: ThreadId, text: &str) {
    let handle = runtime
        .prompt_thread(thread, Prompt::text(text))
        .await
        .unwrap()
        .started()
        .unwrap();
    completed(handle).await;
}

/// Um grupo de hooks do `PreToolUse` com matcher `Read`.
fn on_read(hooks: &[Value]) -> Value {
    json!({ "PreToolUse": [{ "matcher": "Read", "hooks": hooks }] })
}

fn lines(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hooks_of_a_skill_the_model_loads_hold_until_the_end_of_the_thread() {
    let project = Project::new().await;
    project.skill("guarda", &on_read(&[project.logging("guarda", 0, None)]));
    project.call("read_file", &json!({ "path": "antes" }));
    project.call("skill", &json!({ "name": "guarda" }));
    project.read(&["depois"]);

    let thread = project.start("Use a guarda").await;
    project.read(&["outro"]);
    prompt(&project.other_process().await, thread, "De novo").await;

    assert_eq!(project.seen("guarda"), lines(&["depois", "outro"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skill_invoked_by_name_brings_its_hooks_from_the_first_round() {
    let project = Project::new().await;
    project.skill("guarda", &on_read(&[project.logging("guarda", 0, None)]));
    project.read(&["primeiro"]);

    let thread = project.start("/guarda").await;
    project.read(&["seguinte"]);
    prompt(&project.env.runtime, thread, "De novo").await;

    assert_eq!(project.seen("guarda"), lines(&["primeiro", "seguinte"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_once_hook_leaves_after_its_first_good_run_even_in_another_process() {
    let project = Project::new().await;
    project.skill(
        "guarda",
        &on_read(&[
            project.logging("uma-vez", 0, Some(true)),
            project.logging("falha", 1, Some(true)),
            project.logging("sempre", 0, Some(false)),
        ]),
    );
    let settings = project.env.runtime.instance().settings();
    fs::write(
        &settings,
        json!({ "hooks": on_read(&[project.logging("settings", 0, Some(true))]) }).to_string(),
    )
    .unwrap();
    project.read(&["um", "dois"]);

    let thread = project.start("/guarda").await;
    project.read(&["três"]);
    prompt(&project.other_process().await, thread, "De novo").await;

    assert_eq!(project.seen("uma-vez"), lines(&["um"]));
    let all = lines(&["um", "dois", "três"]);
    assert_eq!(project.seen("falha"), all);
    assert_eq!(project.seen("sempre"), all);
    assert_eq!(project.seen("settings"), all);
}

#[tokio::test(flavor = "multi_thread")]
async fn invoking_the_skill_again_brings_its_once_hook_back_and_its_hooks_run_once() {
    let project = Project::new().await;
    project.skill(
        "guarda",
        &on_read(&[
            project.logging("uma-vez", 0, Some(true)),
            project.logging("sempre", 0, None),
        ]),
    );
    project.read(&["um", "dois"]);
    let thread = project.start("/guarda").await;

    project.read(&["três"]);
    prompt(&project.env.runtime, thread, "/guarda de novo").await;

    assert_eq!(project.seen("uma-vez"), lines(&["um", "três"]));
    assert_eq!(project.seen("sempre"), lines(&["um", "dois", "três"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skill_hook_equal_to_a_settings_hook_runs_once() {
    let project = Project::new().await;
    let hook = project.logging("igual", 0, None);
    project.skill(
        "guarda",
        &on_read(&[hook.clone(), project.logging("da-skill", 0, None)]),
    );
    fs::write(
        project.env.runtime.instance().settings(),
        json!({ "hooks": on_read(&[hook]) }).to_string(),
    )
    .unwrap();
    project.read(&["um"]);

    project.start("/guarda").await;

    assert_eq!(project.seen("da-skill"), lines(&["um"]));
    assert_eq!(project.seen("igual"), lines(&["um"]));
}
