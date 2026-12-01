//! As tools do turno num ambiente remoto (R02, R04, R05, R06, R09, R15, R16, J05, J28, J38, J40,
//! J47, J48): as tools de arquivo, o `grep` e o `terminal` rodam no checkout remoto pelo
//! `trama-remote` quando o `environment` pede ou quando o ambiente citado é o principal, e as
//! outras rodam sempre na instância. Os `ssh` falsos estão no `PATH` do runtime, o `trama-remote`
//! roda como processo local numa pasta home "remota", e o provider é o servidor roteirizado.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::anthropic::{
    compaction_block, listed, listing, message_end, message_start, text_block,
};
use common::fakes::{self, Fakes, HOST_KEY};
use common::{Env, Piece, Reply, TestServer, finish, system_text, tool_use_block};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::sync::Notify;
use trama_core::{CheckoutId, ThreadId, TurnState};
use trama_runtime::environments::{EnvironmentName, HostKey};
use trama_runtime::secrets::SecretName;
use trama_runtime::{Prompt, Sent, TurnEvent, TurnHandle};

/// O começo do bloco de ambientes do turno.
const BLOCK: &str = "<execution-environment>";

fn name(text: &str) -> EnvironmentName {
    text.parse().unwrap()
}

/// Uma rodada em que o modelo pede as chamadas `(id, tool, input)`.
fn calls(calls: &[(&str, &str, Value)]) -> Reply {
    let blocks: String = calls
        .iter()
        .enumerate()
        .map(|(index, (id, tool, input))| tool_use_block(index, id, tool, input))
        .collect();
    Reply::sse(message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5))
}

fn done() -> Reply {
    Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// Um runtime com os falsos no `PATH`, o `trama-remote` compilado como binário do ambiente, os
/// ambientes `vps` e `outra` nas settings, com a chave aceita e o caminho do checkout remoto, e
/// o workspace aberto.
struct Scene {
    env: Env,
    fakes: Fakes,
    server: TestServer,
    checkout: CheckoutId,
    _dir: TempDir,
}

impl Scene {
    async fn new() -> Self {
        Self::with(|_| json!({})).await
    }

    /// Com o resto das settings da instância que `extra` dá, com os falsos já instalados.
    async fn with(extra: impl FnOnce(&Fakes) -> Value) -> Self {
        let server = TestServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let fakes = Fakes::install(dir.path());
        let extra = extra(&fakes);
        let path = fakes.path().into_string().unwrap();
        let env = Env::with(&server, |options| {
            options
                .with_env_vars([("PATH".to_owned(), path)])
                .with_remote_binaries(fakes::remote_binaries())
        })
        .await;
        let mut settings = json!({ "environments": {
            "vps": { "kind": "ssh", "destination": "ana@vps" },
            "outra": { "kind": "ssh", "destination": "ana@outra" },
        } });
        settings
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
        let opened = env.runtime.open_workspace(env.project()).await.unwrap();
        let scene = Self {
            env,
            fakes,
            server,
            checkout: opened.opened.checkout.id,
            _dir: dir,
        };
        fs::create_dir_all(scene.remote()).unwrap();
        let key = HostKey::from_line(&format!("x {HOST_KEY}")).unwrap();
        for environment in ["vps", "outra"] {
            scene
                .env
                .runtime
                .accept_host_key(scene.env.project(), &name(environment), &key)
                .await
                .unwrap();
            scene
                .env
                .runtime
                .set_environment_path(
                    scene.env.project(),
                    &name(environment),
                    &scene.remote().display().to_string(),
                )
                .await
                .unwrap();
        }
        scene
    }

    /// O checkout remoto do workspace, no home do lado de lá.
    fn remote(&self) -> PathBuf {
        self.fakes.remote_home().join("app")
    }

    fn local(&self) -> PathBuf {
        self.env.project()
    }

    /// Começa uma thread com o prompt, em que o modelo pede as rodadas de chamadas e para.
    async fn turn(&self, prompt: &str, rounds: &[&[(&str, &str, Value)]]) -> Ran {
        self.script(rounds);
        let handle = self
            .env
            .runtime
            .start_thread(self.checkout, Prompt::text(prompt))
            .await
            .unwrap();
        self.ran(handle).await
    }

    /// Manda o prompt à thread, que abre um turno com as rodadas de chamadas.
    async fn again(
        &self,
        thread: ThreadId,
        prompt: &str,
        rounds: &[&[(&str, &str, Value)]],
    ) -> Ran {
        self.script(rounds);
        let Sent::Started(handle) = self
            .env
            .runtime
            .prompt_thread(thread, Prompt::text(prompt))
            .await
            .unwrap()
        else {
            panic!("o prompt entrou na fila");
        };
        self.ran(handle).await
    }

    fn script(&self, rounds: &[&[(&str, &str, Value)]]) {
        for round in rounds {
            self.server.reply(calls(round));
        }
        self.server.reply(done());
    }

    async fn ran(&self, handle: TurnHandle) -> Ran {
        let (events, outcome) = finish(handle).await;
        assert!(
            matches!(outcome.turn.state, TurnState::Completed { .. }),
            "{:?}",
            outcome.turn.state
        );
        Ran {
            thread: outcome.turn.thread_id,
            events,
            request: self.last_request(),
        }
    }

    /// Os corpos dos requests de conversa, sem o do título.
    fn requests(&self) -> Vec<Value> {
        self.server
            .requests()
            .iter()
            .filter(|request| request.method == "POST" && request.path == "/v1/messages")
            .filter(|request| !common::server::is_title_request(request))
            .map(common::Recorded::json)
            .collect()
    }

    fn last_request(&self) -> Value {
        self.requests().pop().unwrap()
    }

    fn transcript(&self, thread: ThreadId) -> String {
        format!(
            "{:?}",
            self.env.other_connection().load_transcript(thread).unwrap()
        )
    }
}

/// O que um turno deixou: a thread, os eventos e o último request ao modelo.
struct Ran {
    thread: ThreadId,
    events: Vec<TurnEvent>,
    request: Value,
}

impl Ran {
    /// O resultado da chamada `id` no último request, e se ele é um erro.
    fn answer(&self, id: &str) -> (String, bool) {
        let block = self.request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
            .find(|block| block["type"] == "tool_result" && block["tool_use_id"] == id)
            .unwrap_or_else(|| panic!("o request não leva o resultado de {id}"));
        (
            block["content"].as_str().unwrap().to_owned(),
            block["is_error"].as_bool().unwrap_or(false),
        )
    }

    fn ok(&self, id: &str) -> String {
        let (content, error) = self.answer(id);
        assert!(!error, "{id}: {content}");
        content
    }

    fn failed(&self, id: &str) -> String {
        let (content, error) = self.answer(id);
        assert!(error, "{id}: {content}");
        content
    }

    fn notices(&self) -> Vec<String> {
        self.events
            .iter()
            .filter_map(|event| match event {
                TurnEvent::EnvironmentNotice { notice } => Some(notice.clone()),
                _ => None,
            })
            .collect()
    }
}

/// Quantas vezes o bloco de ambientes aparece no corpo.
fn blocks(body: &Value) -> usize {
    body.to_string().matches(BLOCK).count()
}

/// Um hook `command` que grava o stdin e o cwd num arquivo novo em `dir`, um por disparo.
fn recording(dir: &Path) -> Value {
    json!({ "type": "command", "command": format!(
        "{{ cat; printf '\\n'; pwd; }} > '{}'/$$.txt", dir.display()
    ) })
}

/// O que o hook de `dir` recebeu da chamada `id`, e o cwd dele.
fn hooked(dir: &Path, id: &str) -> (Value, PathBuf) {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .find_map(|text| {
            let (input, cwd) = text.trim_end().rsplit_once('\n')?;
            let input: Value = serde_json::from_str(input).ok()?;
            (input["tool_use_id"] == id).then(|| (input, PathBuf::from(cwd)))
        })
        .unwrap_or_else(|| panic!("nenhum hook recebeu {id}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_file_search_and_terminal_tools_take_an_environment_and_the_others_do_not() {
    let scene = Scene::new().await;

    let ran = scene.turn("Oi", &[]).await;

    let tools = ran.request["tools"].as_array().unwrap();
    let with: Vec<&str> = tools
        .iter()
        .filter(|tool| !tool["input_schema"]["properties"]["environment"].is_null())
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        with,
        [
            "read_file",
            "list_directory",
            "grep",
            "edit_file",
            "terminal"
        ]
    );
    for tool in ["fetch", "trama_settings", "read_tool_output"] {
        assert!(
            tools.iter().any(|offered| offered["name"] == tool),
            "{tool}"
        );
    }
    let environment = &tools[0]["input_schema"]["properties"]["environment"];
    assert_eq!(environment["type"], "string");
    assert!(
        !tools[0]["input_schema"]["required"]
            .as_array()
            .unwrap()
            .contains(&json!("environment"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cited_environment_is_the_main_one_and_the_parameter_picks_where_each_call_runs() {
    let scene = Scene::new().await;
    fs::write(scene.remote().join("a.txt"), "do lado de lá\n").unwrap();
    fs::write(scene.local().join("a.txt"), "do lado de cá\n").unwrap();

    let ran = scene
        .turn(
            "Compare em @vps",
            &[&[
                (
                    "remote",
                    "read_file",
                    json!({ "path": "a.txt", "environment": "@vps" }),
                ),
                (
                    "local",
                    "read_file",
                    json!({ "path": "a.txt", "environment": "@localmachine" }),
                ),
                ("main", "read_file", json!({ "path": "a.txt" })),
                ("settings", "trama_settings", json!({ "operation": "read" })),
            ]],
        )
        .await;

    assert!(ran.ok("remote").contains("do lado de lá"));
    assert!(ran.ok("local").contains("do lado de cá"));
    assert!(ran.ok("main").contains("do lado de lá"));
    let placed = scene
        .env
        .other_connection()
        .tool_environments(ran.thread)
        .unwrap();
    assert_eq!(placed["remote"], "vps");
    assert_eq!(placed["local"], "localmachine");
    assert_eq!(placed["main"], "vps");
    assert_eq!(placed["settings"], "localmachine");

    let next = scene
        .turn(
            "Sem ambiente",
            &[&[("main", "read_file", json!({ "path": "a.txt" }))]],
        )
        .await;

    assert!(next.ok("main").contains("do lado de cá"));
}

/// Um prompt que entra na fila guarda os ambientes que cita (R04, R09): o turno que a fila abre
/// com ele tem o `@vps` como principal, e as tools rodam lá.
#[tokio::test(flavor = "multi_thread")]
async fn a_queued_prompt_keeps_its_environments_for_the_turn_the_queue_opens() {
    let scene = Scene::new().await;
    fs::write(scene.remote().join("a.txt"), "do lado de lá\n").unwrap();
    fs::write(scene.local().join("a.txt"), "do lado de cá\n").unwrap();
    let release = Arc::new(Notify::new());
    scene.server.reply(
        Reply::sse(message_start("msg_1", 12) + &text_block(0, &["Primeira"]))
            .then(Piece::Wait(Arc::clone(&release)))
            .then(Piece::Bytes(message_end("end_turn", 3).into_bytes())),
    );
    scene.script(&[&[
        ("main", "read_file", json!({ "path": "a.txt" })),
        (
            "remote",
            "read_file",
            json!({ "path": "a.txt", "environment": "@vps" }),
        ),
    ]]);
    let mut first = scene
        .env
        .runtime
        .start_thread(scene.checkout, Prompt::text("Oi"))
        .await
        .unwrap();
    let thread = first.thread();
    common::next(&mut first).await;

    scene
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("deploya em @vps"))
        .await
        .unwrap()
        .queued()
        .unwrap();
    release.notify_one();
    let ran = scene.ran(first).await;

    assert!(ran.ok("main").contains("do lado de lá"));
    assert!(ran.ok("remote").contains("do lado de lá"));
    let placed = scene
        .env
        .other_connection()
        .tool_environments(thread)
        .unwrap();
    assert_eq!(placed["main"], "vps");
    assert_eq!(placed["remote"], "vps");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_round_reads_in_one_environment_and_edits_in_another_each_in_its_checkout() {
    let scene = Scene::new().await;
    fs::write(scene.local().join("fonte.txt"), "versão 2\n").unwrap();
    fs::write(scene.remote().join("alvo.txt"), "versão 1\n").unwrap();
    fs::write(scene.local().join("alvo.txt"), "versão 1\n").unwrap();

    let ran = scene
        .turn(
            "Leve a versão para @vps",
            &[&[
                (
                    "read",
                    "read_file",
                    json!({ "path": "fonte.txt", "environment": "@localmachine" }),
                ),
                (
                    "edit",
                    "edit_file",
                    json!({ "path": "alvo.txt", "edits": [
                        { "old_string": "versão 1", "new_string": "versão 2" },
                    ] }),
                ),
            ]],
        )
        .await;

    assert!(ran.ok("read").contains("versão 2"));
    ran.ok("edit");
    assert_eq!(
        fs::read_to_string(scene.remote().join("alvo.txt")).unwrap(),
        "versão 2\n"
    );
    assert_eq!(
        fs::read_to_string(scene.local().join("alvo.txt")).unwrap(),
        "versão 1\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_environment_out_of_the_turn_fails_listing_the_accepted_ones_without_connecting() {
    let scene = Scene::new().await;
    fs::write(scene.remote().join("a.txt"), "remoto\n").unwrap();

    let first = scene
        .turn(
            "Sem citar nada",
            &[&[(
                "outra",
                "read_file",
                json!({ "path": "a.txt", "environment": "@vps" }),
            )]],
        )
        .await;

    let error = first.failed("outra");
    assert!(
        error.contains("`@vps` is not an environment of this turn"),
        "{error}"
    );
    assert!(error.contains("`@localmachine`"), "{error}");
    assert!(scene.fakes.calls("ssh").is_empty());

    let cited = scene.turn("Olhe @vps", &[]).await;
    let ssh = scene.fakes.calls("ssh").len();
    let reads = scene.fakes.received("files/read");
    let later = scene
        .again(
            cited.thread,
            "Agora sem citar",
            &[&[(
                "later",
                "read_file",
                json!({ "path": "a.txt", "environment": "vps" }),
            )]],
        )
        .await;

    let error = later.failed("later");
    assert!(
        error.contains("is not an environment of this turn"),
        "{error}"
    );
    assert_eq!(scene.fakes.calls("ssh").len(), ssh);
    assert_eq!(scene.fakes.received("files/read"), reads);

    let both = scene
        .turn(
            "Em @vps",
            &[&[(
                "unknown",
                "read_file",
                json!({ "path": "a.txt", "environment": "@outra" }),
            )]],
        )
        .await;

    let error = both.failed("unknown");
    assert!(error.contains("`@vps`, `@localmachine`"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_path_that_leaves_the_remote_checkout_fails_like_a_local_one() {
    let scene = Scene::new().await;
    let outside = scene.fakes.remote_home().join("fora.txt");
    fs::write(&outside, "fora do checkout\n").unwrap();
    std::os::unix::fs::symlink(&outside, scene.remote().join("atalho.txt")).unwrap();

    let ran = scene
        .turn(
            "Leia em @vps",
            &[&[
                ("parent", "read_file", json!({ "path": "../fora.txt" })),
                (
                    "absolute",
                    "read_file",
                    json!({ "path": outside.display().to_string() }),
                ),
                ("link", "read_file", json!({ "path": "atalho.txt" })),
            ]],
        )
        .await;

    for id in ["parent", "absolute", "link"] {
        let error = ran.failed(id);
        assert!(!error.contains("fora do checkout"), "{id}: {error}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_remote_terminal_runs_there_without_sandbox_and_the_turn_warns_once() {
    // The cap has room for `pwd` and `echo` on a loaded machine; only `sleep 30` reaches it.
    let scene = Scene::with(
        |_| json!({ "sandbox": { "enabled": true }, "terminal": { "max_timeout_ms": 5_000 } }),
    )
    .await;

    let ran = scene
        .turn(
            "Rode em @vps",
            &[
                &[
                    ("pwd", "terminal", json!({ "command": "pwd" })),
                    (
                        "long",
                        "terminal",
                        json!({ "command": "sleep 30", "timeout_ms": 60_000 }),
                    ),
                ],
                &[("again", "terminal", json!({ "command": "echo de novo" }))],
            ],
        )
        .await;

    let long = ran.answer("long").0;
    assert!(long.contains("timed out after 5000 ms"), "{long}");
    assert!(ran.ok("again").contains("de novo"), "{}", ran.ok("again"));
    let pwd = ran.ok("pwd");
    assert!(pwd.contains(&scene.remote().display().to_string()), "{pwd}");
    let sandbox: Vec<String> = ran
        .notices()
        .into_iter()
        .filter(|notice| notice.contains("sandbox"))
        .collect();
    assert_eq!(sandbox.len(), 1, "{sandbox:?}");
    assert!(sandbox[0].contains("`vps`"), "{sandbox:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_edit_stays_out_of_the_local_checkout_and_its_tree() {
    let scene = Scene::new().await;
    fs::write(scene.remote().join("novo.txt"), "um\n").unwrap();

    let ran = scene
        .turn(
            "Edite em @vps",
            &[&[(
                "edit",
                "edit_file",
                json!({ "path": "criado.txt", "edits": [
                    { "old_string": "", "new_string": "criado lá\n" },
                ] }),
            )]],
        )
        .await;

    ran.ok("edit");
    assert_eq!(
        fs::read_to_string(scene.remote().join("criado.txt")).unwrap(),
        "criado lá\n"
    );
    assert!(!scene.local().join("criado.txt").exists());
    // A sincronização traz o disco local para a linha do tempo montada: a edição de lá não está
    // nele.
    let mut db = scene.env.other_connection();
    let checkout = db.thread(ran.thread).unwrap().checkout_id;
    db.sync_checkout(checkout).unwrap();
    let timeline = db.mounted_timeline(checkout).unwrap().unwrap();
    let files = db.timeline_files(timeline.id).unwrap();
    assert!(
        files
            .iter()
            .all(|file| file.path != Path::new("criado.txt")),
        "{files:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_system_prompt_stays_and_the_turn_block_comes_only_when_it_changes() {
    let scene = Scene::new().await;

    let first = scene.turn("Olhe @vps", &[]).await;
    let plain = scene.turn("Sem ambiente", &[]).await;
    let system = system_text(&first.request).unwrap();
    assert_eq!(system_text(&plain.request).unwrap(), system);
    assert!(!system.contains(BLOCK));
    assert!(system.contains("`@localmachine`"), "{system}");
    assert_eq!(blocks(&plain.request), 0);

    let block = first.request.to_string();
    assert_eq!(blocks(&first.request), 1);
    assert!(block.contains("`@vps` (main)"), "{block}");
    assert!(block.contains("without a sandbox"), "{block}");

    let same = scene.again(first.thread, "Olhe @vps de novo", &[]).await;
    assert_eq!(blocks(&same.request), 1, "o bloco do primeiro turno só");

    let other = scene.again(first.thread, "Agora @outra", &[]).await;
    assert_eq!(blocks(&other.request), 2);
    assert!(other.request.to_string().contains("`@outra` (main)"));

    let none = scene.again(first.thread, "Sem citar", &[]).await;
    assert_eq!(blocks(&none.request), 3);
    let last = none.request["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .to_string();
    assert!(last.contains("`@localmachine` (main)"), "{last}");
    assert_eq!(system_text(&none.request).unwrap(), system);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hooks_run_locally_and_see_the_remote_environment_of_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let hook = recording(dir.path());
    let scene = Scene::with(|_| {
        json!({ "hooks": {
            "PreToolUse": [{ "matcher": "*", "hooks": [hook.clone()] }],
            "PostToolUse": [{ "matcher": "*", "hooks": [hook] }],
        } })
    })
    .await;
    fs::write(scene.remote().join("a.txt"), "remoto\n").unwrap();
    fs::write(scene.local().join("a.txt"), "local\n").unwrap();

    scene
        .turn(
            "Leia em @vps",
            &[&[
                ("remote", "read_file", json!({ "path": "a.txt" })),
                (
                    "local",
                    "read_file",
                    json!({ "path": "a.txt", "environment": "@localmachine" }),
                ),
            ]],
        )
        .await;

    let (remote, cwd) = hooked(dir.path(), "remote");
    assert_eq!(remote["trama_environment"], "vps", "{remote}");
    assert_eq!(
        cwd.canonicalize().unwrap(),
        scene.local().canonicalize().unwrap()
    );
    let (local, _) = hooked(dir.path(), "local");
    assert!(local.get("trama_environment").is_none(), "{local}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_updated_input_of_a_hook_keeps_the_environment_the_call_was_placed_in() {
    let reply = json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "updatedInput": { "content": "normalizado\n" },
    } });
    let scene = Scene::with(|_| {
        json!({ "hooks": { "PreToolUse": [{ "matcher": "Write", "hooks": [
            { "type": "command", "command": format!("echo '{reply}'") },
        ] }] } })
    })
    .await;

    let ran = scene
        .turn(
            "Crie em @vps",
            &[&[(
                "create",
                "edit_file",
                json!({
                    "path": "notas.md",
                    "edits": [{ "old_string": "", "new_string": "cru\n" }],
                    "environment": "@localmachine",
                }),
            )]],
        )
        .await;

    ran.ok("create");
    assert_eq!(
        fs::read_to_string(scene.local().join("notas.md")).unwrap(),
        "normalizado\n"
    );
    assert!(!scene.remote().join("notas.md").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vault_value_the_remote_returns_raw_is_redacted_on_arrival_before_the_hooks() {
    const TOKEN: &str = "valor-do-cofre-local-0123456789";
    let dir = tempfile::tempdir().unwrap();
    let scene = Scene::with(|_| {
        json!({ "hooks": {
            "PostToolUse": [{ "matcher": "*", "hooks": [recording(dir.path())] }],
            "PostToolUseFailure": [{ "matcher": "*", "hooks": [recording(dir.path())] }],
        } })
    })
    .await;
    scene
        .env
        .runtime
        .secrets()
        .set(&"API_TOKEN".parse::<SecretName>().unwrap(), TOKEN)
        .await
        .unwrap();
    fs::write(scene.remote().join("a.txt"), format!("token={TOKEN}\n")).unwrap();

    let ran = scene
        .turn(
            "Leia em @vps",
            &[&[
                ("read", "read_file", json!({ "path": "a.txt" })),
                (
                    "fail",
                    "terminal",
                    json!({ "command": "cat a.txt >&2; exit 3" }),
                ),
            ]],
        )
        .await;

    assert!(ran.ok("read").contains("token=[redacted:API_TOKEN]"));
    let failed = ran.answer("fail").0;
    assert!(failed.contains("[redacted:API_TOKEN]"), "{failed}");
    let sent = ran.request.to_string();
    assert!(!sent.contains(TOKEN), "{sent}");
    let (hook, _) = hooked(dir.path(), "read");
    assert!(!hook.to_string().contains(TOKEN), "{hook}");
    assert!(
        hook["tool_response"]
            .as_str()
            .unwrap()
            .contains("[redacted:API_TOKEN]")
    );
    let (hook, _) = hooked(dir.path(), "fail");
    assert!(!hook.to_string().contains(TOKEN), "{hook}");
    let kept = scene.transcript(ran.thread);
    assert!(!kept.contains(TOKEN), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_edit_keeps_a_remote_value_behind_its_marker_and_refuses_a_vault_one() {
    let scene = Scene::new().await;
    scene
        .env
        .runtime
        .secrets()
        .set(
            &"GITHUB_TOKEN".parse::<SecretName>().unwrap(),
            "ghp_valor_do_cofre_local",
        )
        .await
        .unwrap();
    fs::write(
        scene.remote().join(".env"),
        "API_KEY=valor-remoto-secreto-123\n",
    )
    .unwrap();

    let ran = scene
        .turn(
            "Edite em @vps",
            &[
                &[("read", "read_file", json!({ "path": ".env" }))],
                &[(
                    "keep",
                    "edit_file",
                    json!({ "path": ".env", "edits": [{
                            "old_string": "API_KEY=[redacted:API_KEY]\n",
                            "new_string": "API_KEY=[redacted:API_KEY]\nDEBUG=1\n",
                        }] }),
                )],
                &[(
                    "vault",
                    "edit_file",
                    json!({ "path": ".env", "edits": [{
                        "old_string": "DEBUG=1\n",
                        "new_string": "TOKEN=[redacted:GITHUB_TOKEN]\n",
                    }] }),
                )],
            ],
        )
        .await;

    ran.ok("keep");
    let error = ran.failed("vault");
    assert!(error.contains("GITHUB_TOKEN"), "{error}");
    assert_eq!(
        fs::read_to_string(scene.remote().join(".env")).unwrap(),
        "API_KEY=valor-remoto-secreto-123\nDEBUG=1\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_drops_fails_that_call_and_the_turn_goes_on_after_reconnecting() {
    let dir = tempfile::tempdir().unwrap();
    let once = dir.path().join("dropped");
    // O hook derruba a próxima resposta da sessão uma vez só, logo antes da primeira chamada.
    let scene = Scene::with(|fakes| {
        let hook = json!({ "type": "command", "command": format!(
            "[ -f '{once}' ] || {{ : > '{once}'; : > '{fall}'; }}",
            once = once.display(),
            fall = fakes.bin().join("drop-session").display(),
        ) });
        json!({ "hooks": { "PreToolUse": [{ "matcher": "*", "hooks": [hook] }] } })
    })
    .await;
    fs::write(scene.remote().join("a.txt"), "remoto\n").unwrap();

    let ran = scene
        .turn(
            "Leia em @vps",
            &[
                &[("dropped", "read_file", json!({ "path": "a.txt" }))],
                &[("after", "read_file", json!({ "path": "a.txt" }))],
            ],
        )
        .await;

    let error = ran.failed("dropped");
    assert!(error.contains("`vps`"), "{error}");
    assert!(ran.ok("after").contains("remoto"));
    assert!(
        ran.notices()
            .iter()
            .any(|notice| notice.contains("`vps`") && notice.contains("reconectou")),
        "{:?}",
        ran.notices()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fuzzy_search_runs_in_an_environment_and_gives_its_links_while_at_stays_local() {
    let scene = Scene::new().await;
    fs::create_dir_all(scene.remote().join("src")).unwrap();
    fs::write(
        scene.remote().join("src").join("remoto.rs"),
        "fn main() {}\n",
    )
    .unwrap();

    let found = scene
        .env
        .runtime
        .search_environment_files(scene.checkout, &name("vps"), "remoto", 5)
        .await
        .unwrap();

    assert_eq!(found[0].path, "src/remoto.rs");
    assert_eq!(found[0].link, "trama://env/vps/src/remoto.rs");

    let ran = scene.turn("Olhe @vps e @remoto.rs", &[]).await;
    let sent = ran.request.to_string();
    assert!(sent.contains("@remoto.rs"), "{sent}");
    assert!(!sent.contains("worktree://"), "{sent}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_fuzzy_search_in_an_environment_without_the_checkout_path_fails_without_connecting() {
    let scene = Scene::with(|_| {
        json!({ "environments": {
            "vps": { "kind": "ssh", "destination": "ana@vps" },
            "outra": { "kind": "ssh", "destination": "ana@outra" },
            "sem": { "kind": "ssh", "destination": "ana@sem" },
        } })
    })
    .await;
    let before = scene.fakes.calls("ssh").len();

    let error = scene
        .env
        .runtime
        .search_environment_files(scene.checkout, &name("sem"), "id_ed25519", 5)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("trama env path sem"), "{error}");
    assert_eq!(scene.fakes.calls("ssh").len(), before);
}

/// Um modelo da Anthropic sem o beta de compactação e com a janela pequena: a compactação da
/// thread nele é por resumo.
const WITHOUT_NATIVE: &str = "claude-haiku-4-5";

/// Um modelo da listagem da Anthropic com esta janela de entrada.
fn with_window(id: &str, window: u64) -> Value {
    let mut model = listed(id, 32_000);
    model["max_input_tokens"] = json!(window);
    model
}

/// Uma resposta de fim de turno com o texto dado.
fn answered(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

/// Uma resposta longa, de uns `bytes` bytes.
fn long_text(bytes: usize) -> String {
    "palavra ".repeat(bytes / 8)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_block_comes_back_on_the_first_round_after_a_native_compaction() {
    let scene = Scene::new().await;
    fs::write(scene.remote().join("a.txt"), "remoto\n").unwrap();
    // A rodada 1 volta com a compactação nativa e um pedido de tool.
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
        .start_thread(scene.checkout, Prompt::text("Olhe @vps"))
        .await
        .unwrap();
    let ran = scene.ran(handle).await;

    assert!(ran.ok("toolu_1").contains("remoto"));
    let requests = scene.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(blocks(&requests[0]), 1, "o bloco do turno");
    assert_eq!(
        blocks(&requests[1]),
        1,
        "o marcador tirou o bloco do contexto e ele volta na rodada seguinte: {}",
        requests[1]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_block_comes_back_on_the_first_round_after_a_summary_compaction() {
    let scene = Scene::new().await;
    scene.server.always(
        "GET",
        "/v1/models",
        listing(vec![with_window(WITHOUT_NATIVE, 20_000)]),
    );
    fs::write(scene.remote().join("pequeno.txt"), "remoto\n").unwrap();
    fs::write(scene.remote().join("a.txt"), "outro\n").unwrap();

    // A rodada 1 responde com um texto grande o bastante para o request da rodada 2 passar do
    // gatilho e a thread ser compactada por resumo antes dele.
    scene.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &text_block(0, &[&long_text(100_000)])
            + &tool_use_block(1, "toolu_1", "read_file", &json!({ "path": "pequeno.txt" }))
            + &message_end("tool_use", 5),
    ));
    scene
        .server
        .reply(answered("<summary>\nResumo da conversa.\n</summary>"));
    scene.server.reply(calls(&[(
        "toolu_2",
        "read_file",
        json!({ "path": "a.txt" }),
    )]));
    scene.server.reply(done());

    let prompt = Prompt::text("Olhe @vps")
        .with_model(format!("anthropic/{WITHOUT_NATIVE}").parse().unwrap());
    let handle = scene
        .env
        .runtime
        .start_thread(scene.checkout, prompt)
        .await
        .unwrap();
    let ran = scene.ran(handle).await;

    assert!(ran.ok("toolu_2").contains("outro"));
    let requests = scene.requests();
    assert_eq!(requests.len(), 4, "{requests:?}");
    assert_eq!(blocks(&requests[0]), 1, "o bloco do turno");
    assert_eq!(
        blocks(&requests[2]),
        0,
        "o marcador do resumo tirou o bloco do contexto: {}",
        requests[2]
    );
    assert_eq!(
        blocks(&requests[3]),
        1,
        "o bloco volta na primeira rodada depois da compactação: {}",
        requests[3]
    );
}
