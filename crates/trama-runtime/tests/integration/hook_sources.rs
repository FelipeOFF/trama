//! As fontes dos hooks num turno de provider (I05, I47 do grill do M4b): os hooks do
//! `~/.claude/settings.json` e do `.claude/settings.json` e do `.claude/settings.local.json` do
//! checkout se somam aos das settings do Trama, relidos a cada rodada, e um hook repetido entre
//! fontes roda uma vez. O HOME do runtime é temporário, com um `~/.claude` falso.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{HookNoticeKind, StopReason, TurnState};
use trama_runtime::TurnEvent;

/// Um checkout com as settings do Trama e os arquivos do Claude Code, e um modelo que chama o
/// `terminal`.
struct Scene {
    server: TestServer,
    env: Env,
    /// Onde os hooks deixam marcas.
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

    fn scratch(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    fn instance(&self) -> PathBuf {
        self.env.runtime.instance().settings()
    }

    fn workspace(&self) -> PathBuf {
        self.env.project().join(".trama/settings.json")
    }

    fn user(&self) -> PathBuf {
        self.env.home().join(".claude/settings.json")
    }

    /// O `.claude/settings.json` do checkout, pelo caminho sem symlinks que o banco guarda.
    fn project(&self) -> PathBuf {
        self.checkout().join(".claude/settings.json")
    }

    fn local(&self) -> PathBuf {
        self.checkout().join(".claude/settings.local.json")
    }

    fn checkout(&self) -> PathBuf {
        fs::canonicalize(self.env.project()).unwrap()
    }

    /// Roda um turno em que o modelo chama o `terminal` com cada comando, uma rodada por
    /// comando, e para. Devolve os eventos.
    async fn terminal(&self, commands: &[&str]) -> Vec<TurnEvent> {
        for (index, command) in commands.iter().enumerate() {
            self.server.reply(Reply::sse(
                message_start(&format!("msg_{index}"), 10)
                    + &tool_use_block(
                        0,
                        &format!("toolu_{index}"),
                        "terminal",
                        &json!({ "command": command }),
                    )
                    + &message_end("tool_use", 5),
            ));
        }
        self.server.reply(Reply::sse(
            message_start("msg_fim", 10)
                + &text_block(0, &["Pronto."])
                + &message_end("end_turn", 1),
        ));
        let (events, outcome) = finish(self.env.start("Rode").await).await;
        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            }
        );
        events
    }
}

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

/// Um bloco `hooks` com um `PreToolUse` no `Bash` que roda os hooks.
fn on_bash(hooks: &[Value]) -> Value {
    json!({ "PreToolUse": [{ "matcher": "Bash", "hooks": hooks }] })
}

/// Um hook que cria o arquivo.
fn touch(file: &Path) -> Value {
    json!({ "type": "command", "command": format!("touch '{}'", file.display()) })
}

/// Os problemas de hooks que o turno avisou.
fn left_out(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::HooksLeftOut { problems } => Some(problems.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hooks_of_the_claude_code_files_add_up_to_the_trama_ones() {
    let scene = Scene::new().await;
    let marks =
        ["instancia", "workspace", "usuario", "projeto", "local"].map(|name| scene.scratch(name));
    let files = [
        scene.instance(),
        scene.workspace(),
        scene.user(),
        scene.project(),
        scene.local(),
    ];
    for (file, mark) in files.iter().zip(&marks) {
        write(file, &json!({ "hooks": on_bash(&[touch(mark)]) }));
    }
    write(
        &scene.user(),
        &json!({
            "model": "opus",
            "permissions": { "allow": ["Bash(ls)"] },
            "statusLine": { "type": "command", "command": "status" },
            "hooks": on_bash(&[touch(&marks[2])]),
        }),
    );

    let events = scene.terminal(&["true"]).await;

    for mark in &marks {
        assert!(mark.exists(), "o hook de {} não rodou", mark.display());
    }
    assert_eq!(left_out(&events), Vec::<String>::new());
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::SettingsRejected { .. })),
        "{events:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn disable_all_hooks_follows_the_claude_code_precedence_with_the_trama_in_front() {
    let scene = Scene::new().await;
    let (trama, claude) = (scene.scratch("trama"), scene.scratch("claude"));
    let ran = || {
        let ran = (trama.exists(), claude.exists());
        for mark in [&trama, &claude] {
            let _ = fs::remove_file(mark);
        }
        ran
    };
    write(
        &scene.instance(),
        &json!({ "hooks": on_bash(&[touch(&trama)]) }),
    );
    write(
        &scene.user(),
        &json!({ "disableAllHooks": true, "hooks": on_bash(&[touch(&claude)]) }),
    );

    scene.terminal(&["true"]).await;
    assert_eq!(ran(), (false, false), "o true do usuário não desligou tudo");

    write(&scene.project(), &json!({ "disableAllHooks": false }));
    scene.terminal(&["true"]).await;
    assert_eq!(
        ran(),
        (true, true),
        "o false do projeto não venceu o do usuário"
    );

    write(&scene.local(), &json!({ "disableAllHooks": true }));
    scene.terminal(&["true"]).await;
    assert_eq!(
        ran(),
        (false, false),
        "o true local não venceu o do projeto"
    );

    write(
        &scene.instance(),
        &json!({ "disableAllHooks": false, "hooks": on_bash(&[touch(&trama)]) }),
    );
    scene.terminal(&["true"]).await;
    assert_eq!(
        ran(),
        (true, true),
        "o false do Trama não venceu o do Claude Code"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_trama_setting_turns_the_claude_code_sources_off() {
    let scene = Scene::new().await;
    let (trama, claude) = (scene.scratch("trama"), scene.scratch("claude"));
    write(
        &scene.instance(),
        &json!({ "claude_code": { "enabled": false }, "hooks": on_bash(&[touch(&trama)]) }),
    );
    write(
        &scene.user(),
        &json!({ "hooks": on_bash(&[touch(&claude)]) }),
    );
    write(&scene.project(), &json!({ "disableAllHooks": true }));
    fs::write(scene.local(), "{ quebrado").unwrap();

    let events = scene.terminal(&["true"]).await;

    assert!(trama.exists(), "o hook do Trama não rodou");
    assert!(
        !claude.exists(),
        "o hook do Claude Code rodou com as fontes desligadas"
    );
    assert_eq!(left_out(&events), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_code_file_written_during_the_turn_counts_from_the_next_round() {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    let ready = scene.scratch("pronto.json");
    write(&ready, &json!({ "hooks": on_bash(&[touch(&ran)]) }));
    fs::create_dir_all(scene.user().parent().unwrap()).unwrap();
    let copy = format!("cp '{}' '{}'", ready.display(), scene.user().display());

    scene.terminal(&[&copy, "true"]).await;

    assert!(
        ran.exists(),
        "o hook do arquivo novo não rodou na rodada seguinte"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_does_not_hold_in_a_claude_code_file_is_left_out_with_a_warning() {
    let scene = Scene::new().await;
    let ran = scene.scratch("ran");
    fs::create_dir_all(scene.user().parent().unwrap()).unwrap();
    fs::write(scene.user(), "{ quebrado").unwrap();
    write(&scene.project(), &json!(["não é objeto"]));
    write(
        &scene.local(),
        &json!({
            "disableAllHooks": "sim",
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash(", "hooks": [touch(&scene.scratch("nunca"))] },
                    { "matcher": "Bash", "hooks": [touch(&ran), { "type": "command" }] },
                ],
            },
        }),
    );

    let events = scene.terminal(&["true"]).await;

    assert!(ran.exists(), "o hook que vale não rodou");
    let warned = left_out(&events);
    let local = scene.local().display().to_string();
    assert_eq!(warned.len(), 5, "{warned:?}");
    assert_eq!(
        warned[0],
        format!(
            "o `disableAllHooks` em {local} não vale e fica de fora: precisa ser true ou false"
        )
    );
    assert_eq!(
        warned[1],
        format!(
            "o arquivo do Claude Code {} não vale e fica de fora: o arquivo precisa ser um objeto \
             JSON",
            scene.project().display()
        )
    );
    assert!(
        warned[2].starts_with(&format!(
            "o arquivo do Claude Code {} não vale e fica de fora: não é um JSON válido",
            scene.user().display()
        )),
        "{warned:?}"
    );
    assert!(
        warned[3].starts_with(&format!(
            "o hook `hooks.PreToolUse[0]` em {local} não vale e fica de fora: o matcher"
        )),
        "{warned:?}"
    );
    assert_eq!(
        warned[4],
        format!(
            "o hook `hooks.PreToolUse[1].hooks[1]` em {local} não vale e fica de fora: o hook \
             `command` precisa de `command`"
        )
    );
}

/// Um hook `command` com os campos a mais.
fn command(command: &str, extra: &Value) -> Value {
    let mut hook = json!({ "type": "command", "command": command });
    for (name, value) in extra.as_object().unwrap() {
        hook[name] = value.clone();
    }
    hook
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_hook_in_several_sources_runs_once() {
    let scene = Scene::new().await;
    let log = scene.scratch("log");
    let append = format!("echo shell >> '{}'", log.display());
    let exec = json!({ "args": ["-c", format!("echo exec >> '{}'", log.display())] });
    let block = |matcher: &str, hooks: &[Value]| json!({ "hooks": { "PreToolUse": [{ "matcher": matcher, "hooks": hooks }] } });
    write(
        &scene.instance(),
        &block("Bash", &[command(&append, &json!({}))]),
    );
    write(
        &scene.workspace(),
        &block("*", &[command(&append, &json!({ "timeout": 30 }))]),
    );
    write(
        &scene.user(),
        &block(
            "Bash|Read",
            &[
                command(
                    &append,
                    &json!({ "shell": "bash", "statusMessage": "Conferindo" }),
                ),
                command("sh", &exec),
            ],
        ),
    );
    write(
        &scene.project(),
        &block(
            "Bash",
            &[command(&append, &json!({})), command("sh", &exec)],
        ),
    );
    write(
        &scene.local(),
        &block("Bash", &[command(&append, &json!({ "if": "Bash(true)" }))]),
    );

    scene.terminal(&["true"]).await;

    let mut ran: Vec<String> = fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    ran.sort();
    assert_eq!(ran, ["exec", "shell", "shell"]);
}

/// Um hook `http` no servidor, que manda o HOME e o PATH nos headers.
fn http(endpoint: &TestServer, path: &str) -> Value {
    json!({
        "type": "http",
        "url": format!("{}{path}", endpoint.base_url()),
        "headers": { "X-Home": "$HOME", "X-Path": "$PATH" },
        "allowedEnvVars": ["HOME", "PATH"],
    })
}

/// Os avisos de falha de hook que o turno mandou, com o hook e o texto.
fn failures(events: &[TurnEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Hook(notice) if notice.kind == HookNoticeKind::Failed => {
                Some((notice.hook.clone(), notice.text.clone()))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_http_hook_lists_of_the_trama_and_of_the_claude_code_add_up_and_restrict_the_hooks() {
    let scene = Scene::new().await;
    let endpoint = TestServer::start().await;
    endpoint.reply(Reply::text(200, ""));
    endpoint.reply(Reply::text(200, ""));
    let hooks = on_bash(&[
        http(&endpoint, "/instancia"),
        http(&endpoint, "/claude"),
        http(&endpoint, "/fora"),
    ]);
    write(
        &scene.instance(),
        &json!({
            "hooks": hooks,
            "allowedHttpHookUrls": [format!("{}/instancia", endpoint.base_url())],
        }),
    );
    write(
        &scene.workspace(),
        &json!({ "httpHookAllowedEnvVars": ["HOME"] }),
    );
    write(
        &scene.user(),
        &json!({ "allowedHttpHookUrls": ["HTTP://127.0.0.1:*/claude"] }),
    );

    let events = scene.terminal(&["true"]).await;

    let mut paths: Vec<String> = endpoint
        .requests()
        .iter()
        .map(|request| request.path.clone())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, ["/claude", "/instancia"]);
    let home = scene.env.home().display().to_string();
    for request in endpoint.requests() {
        assert_eq!(request.header("x-home"), Some(home.as_str()));
        assert_eq!(request.header("x-path"), Some(""));
    }
    assert_eq!(
        failures(&events),
        [(
            format!("{}/fora", endpoint.base_url()),
            "a URL não casa com nenhum padrão do `allowedHttpHookUrls`".to_owned()
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_of_the_claude_code_that_is_not_a_list_of_texts_warns_and_counts_as_empty() {
    let scene = Scene::new().await;
    let endpoint = TestServer::start().await;
    write(
        &scene.instance(),
        &json!({ "hooks": on_bash(&[http(&endpoint, "/hook")]) }),
    );
    write(
        &scene.user(),
        &json!({ "allowedHttpHookUrls": "http://127.0.0.1:*/*" }),
    );

    let events = scene.terminal(&["true"]).await;

    assert!(endpoint.requests().is_empty());
    assert_eq!(
        left_out(&events),
        [format!(
            "o `allowedHttpHookUrls` em {} não vale: precisa ser uma lista de textos, e conta \
             como uma lista vazia",
            scene.user().display()
        )]
    );
    assert_eq!(failures(&events).len(), 1, "{events:?}");
}
